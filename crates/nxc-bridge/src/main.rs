//! Тестовый мост NXC → Ethereum (docs/BRIDGE.md). Только тестовые сети: mainnet программа не запускает.
//!
//! ```text
//! nxc-bridge keygen  --key ФАЙЛ                       создать ключ хранителя (под паролем), показать адрес
//! nxc-bridge address --key ФАЙЛ                       показать адрес хранителя
//! nxc-bridge run --net testnet --node host:port --eth URL --contract 0x… --bridge M1…
//!                --start-height N --eth-start N --dir ПАПКА [--key ФАЙЛ] [--wallet ФАЙЛ]
//!                [--eth-chain 11155111] [--eth-depth N]
//! nxc-bridge combine a.json b.json …                  сложить подписи хранителей в данные вызова mint
//! ```
//! `--key` — хранитель: подписывает выпуск копии за переводы на мост (файлы в `ПАПКА/mint/`).
//! `--wallet` — кошелёк моста: отдаёт NXC за сожжённые копии и возвращает негодные переводы.
//! `--eth-depth N` — верить блоку Ethereum через N блоков; без него — только окончательным.
//! Пароль — с клавиатуры или из `NXC_BRIDGE_PASSWORD` / `NXC_WALLET_PASSWORD`.

mod book;
mod eth;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use book::{Book, Payment, is_payment, safe_height};
use eth::{Address, Mint, Rpc, Signer, hex, parse_address, show_address, unhex};
use nxc_chain::Tx;
use nxc_chain::tx::TRANSFER_BASE_BYTES;
use nxc_consensus::Params;
use nxc_consensus::amount::format_atoms;
use nxc_consensus::fee::min_fee_for_size;
use nxc_consensus::params::{REGTEST, TESTNET};
use nxc_crypto::PublicKey;
use nxc_wallet::{NodeClient, Wallet, keystore};
use serde_json::{Value, json};

/// Тестовая сеть Ethereum Sepolia.
const SEPOLIA: u64 = 11_155_111;
/// Блоков Ethereum в одном запросе событий: у общих узлов больше обычно запрещено.
const LOG_RANGE: u64 = 2_000;
/// Записей истории за раз — сколько даёт узел.
const HISTORY: u16 = 200;

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1).cloned())
}

fn need(name: &str) -> Result<String, String> {
    arg(name).ok_or_else(|| format!("нужен {name}"))
}

fn numeric(name: &str) -> Result<Option<u64>, String> {
    arg(name).map(|v| v.parse().map_err(|_| format!("{name}: нужно число"))).transpose()
}

fn log(s: &str) {
    println!("{s}");
}

fn password(question: &str) -> Result<String, String> {
    std::env::var("NXC_BRIDGE_PASSWORD").or_else(|_| rpassword::prompt_password(question)).map_err(|e| format!("не прочитать пароль: {e}"))
}

fn keygen(path: &str) -> Result<(), String> {
    let first = password("Придумайте пароль ключа хранителя: ")?;
    if first.len() < 8 {
        return Err("пароль короче 8 знаков".into());
    }
    if password("Ещё раз: ")? != first {
        return Err("пароли не совпали".into());
    }
    let signer_secret = loop {
        let mut s = [0u8; 32];
        getrandom::fill(&mut s).map_err(|e| e.to_string())?;
        if Signer::from_secret(&s).is_some() {
            break s;
        }
    };
    // Существующий ключ не перезаписываем никогда.
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| format!("{path}: {e}"))?;
    std::io::Write::write_all(&mut f, &keystore::encrypt(&hex(&signer_secret), &first)).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    println!("Адрес хранителя: {}", show_address(&Signer::from_secret(&signer_secret).expect("проверен").address()));
    Ok(())
}

fn load_key(path: &str) -> Result<Signer, String> {
    let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let text = keystore::decrypt(&data, &password("Пароль ключа хранителя: ")?).map_err(|_| "неверный пароль или файл испорчен")?;
    unhex(&text).and_then(|s| Signer::from_secret(&s)).ok_or_else(|| "в файле не ключ хранителя".into())
}

/// Сложить файлы подписей одного разрешения.
fn combine(files: &[String]) -> Result<(), String> {
    let mut all: Vec<(Address, [u8; 65])> = Vec::new();
    let mut same: Option<(Mint, Value, Value)> = None;
    for f in files {
        let v: Value = std::fs::read_to_string(f).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or_else(|| format!("{f}: не прочитать"))?;
        let bytes = |k: &str| v[k].as_str().and_then(unhex);
        let read = || Some((Mint { deposit: bytes("deposit")?.try_into().ok()?, to: bytes("to")?.try_into().ok()?, amount: v["amount"].as_u64()? }, bytes("signer")?.try_into().ok()?, bytes("signature")?.try_into().ok()?));
        let (m, who, sig) = read().ok_or_else(|| format!("{f}: не разрешение моста"))?;
        let this = (m, v["contract"].clone(), v["chain"].clone());
        if same.as_ref().is_some_and(|s| *s != this) {
            return Err(format!("{f}: подпись под другим разрешением"));
        }
        same = Some(this);
        all.push((who, sig));
    }
    all.sort();
    all.dedup_by_key(|x| x.0);
    let (m, contract, chain) = same.ok_or("нужны файлы подписей")?;
    println!("{}", json!({"contract": contract, "chain": chain, "data": format!("0x{}", hex(&m.calldata(&all.iter().map(|x| x.1).collect::<Vec<_>>())))}));
    Ok(())
}

struct Bridge {
    p: Params,
    node: String,
    rpc: Rpc,
    chain: u64,
    depth: Option<u64>,
    bridge: PublicKey,
    book: Book,
    dir: PathBuf,
    signer: Option<Signer>,
    wallet: Option<Wallet>,
    /// Вершина, до которой блоки уже просмотрены.
    seen: Option<(u64, [u8; 32])>,
    /// Записки своих выплат в блоках, ещё не надёжных, — чтобы не повторить их, если книга потеряна.
    recent: BTreeSet<String>,
}

impl Bridge {
    /// Прочитать новые надёжные блоки Cynix. `true` — книга дошла до надёжной вершины.
    fn read_cynix(&mut self, n: &mut NodeClient) -> Result<bool, String> {
        let io = |e: std::io::Error| format!("узел Cynix: {e}");
        let top = n.account(&self.bridge, 0).map_err(io)?.height;
        let tip = n.blocks(&self.p, top, 1).map_err(io)?[0].header.hash();
        if self.seen == Some((top, tip)) {
            return Ok(true);
        }
        // Хвост от вершины вниз, пока не наберётся нужное число обычных блоков.
        let mut tail = Vec::new();
        let safe = loop {
            let high = tail.last().map_or(top, |b: &nxc_chain::Block| b.header.height.saturating_sub(1));
            self.recent = tail.iter().flat_map(|b| &b.txs).filter_map(|t| self.own_payment(t)).collect();
            if let Some(h) = safe_height(&tail, self.p.bridge_confirmations) {
                break h;
            }
            if high < self.book.next_height || high == 0 || tail.last().is_some_and(|b| b.header.height == 1) {
                self.seen = Some((top, tip));
                return Ok(true);
            }
            let low = high.saturating_sub(49).max(1); // начальный блок узел не отдаёт, переводов в нём нет
            let part = n.blocks(&self.p, low, high - low + 1).map_err(io)?;
            if let (Some(up), Some(down)) = (tail.last(), part.last())
                && up.header.prev_hash != down.header.hash()
            {
                return Ok(false); // цепь сменилась, пока читали, — начать заново
            }
            tail.extend(part.into_iter().rev());
        };
        let anchor = tail.iter().find(|b| b.header.height == safe).expect("блок из хвоста").header.hash();
        while self.book.next_height <= safe {
            let from = self.book.next_height;
            let mut part = n.blocks(&self.p, from, (safe - from + 1).min(self.p.sync_range_blocks)).map_err(io)?;
            // Последний блок куска подтверждает либо надёжная вершина, либо следующий кусок (тогда читаем его там).
            match part.last() {
                Some(b) if b.header.height < safe => drop(part.pop()),
                Some(b) if b.header.hash() != anchor => return Ok(false),
                _ => {}
            }
            for b in part {
                let height = b.header.height;
                let mints = self.book.block(&self.p, &self.bridge, &self.rpc.contract, &b)?;
                for m in mints {
                    self.sign(&m, height)?;
                }
            }
            // Подписи уже на диске: сбой до этой строки лишь повторит их.
            self.book.save()?;
        }
        self.seen = Some((top, tip));
        Ok(true)
    }

    /// Записка, если это выплата самого моста.
    fn own_payment(&self, t: &Tx) -> Option<String> {
        let Tx::Transfer(x) = t else { return None };
        String::from_utf8(x.memo.clone()).ok().filter(|m| x.from == self.bridge && is_payment(m))
    }

    fn sign(&self, m: &Mint, height: u64) -> Result<(), String> {
        log(&format!("перевод на мост в блоке {height}: {} NXC → {}", format_atoms(m.amount), show_address(&m.to)));
        let Some(s) = &self.signer else { return Ok(()) };
        let v = json!({
            "deposit": hex(&m.deposit), "to": show_address(&m.to), "amount": m.amount, "contract": show_address(&self.rpc.contract), "chain": self.chain,
            "signer": show_address(&s.address()), "signature": format!("0x{}", hex(&s.sign(&m.digest(self.chain, &self.rpc.contract)))),
        });
        let f = self.dir.join("mint").join(format!("{}.json", hex(&m.deposit)));
        let tmp = f.with_extension("tmp");
        std::fs::write(&tmp, format!("{v}\n")).and_then(|()| std::fs::rename(&tmp, &f)).map_err(|e| format!("{}: {e}", f.display()))?;
        log(&format!("  подписано: {}", f.display()));
        Ok(())
    }

    fn read_ethereum(&mut self) -> Result<(), String> {
        let Some(safe) = self.rpc.safe_block(self.depth)? else { return Ok(()) };
        while self.book.next_eth <= safe {
            let to = safe.min(self.book.next_eth + LOG_RANGE - 1);
            let list = self.rpc.burns(self.book.next_eth, to)?;
            for b in &list {
                log(&format!("сжигание №{}: вернуть {} NXC → {}", b.id, format_atoms(b.amount), nxc_crypto::wallet_keys::address(&b.key).to_uppercase()));
            }
            self.book.burns(&self.rpc.contract, &list, to)?;
            self.book.save()?;
        }
        Ok(())
    }

    /// Отдать долги. Сначала запись на диск, потом отправка.
    fn pay(&mut self, n: &mut NodeClient) -> Result<(), String> {
        let Some(w) = &self.wallet else { return Ok(()) };
        if self.book.debts.is_empty() {
            return Ok(());
        }
        let io = |e: std::io::Error| format!("узел Cynix: {e}");
        let a = n.account(&self.bridge, 0).map_err(io)?;
        // Копий в обороте вместе с долгами не может быть больше, чем заморожено NXC. Больше —
        // кто-то выпустил копии без настоящих монет: платить нельзя.
        let owed = self.rpc.read_number("totalSupply()")?.saturating_add(self.book.unpaid(a.confirmed));
        if owed > a.balance {
            return Err(format!("ТРЕВОГА: копий и долгов {} NXC, а заморожено {} NXC. Выплаты остановлены", format_atoms(owed), format_atoms(a.balance)));
        }
        let new: Vec<(String, book::Debt)> = self.book.debts.iter().filter(|(k, _)| !self.book.payments.contains_key(*k)).map(|(k, d)| (k.clone(), d.clone())).collect();
        if !new.is_empty() {
            // Книга могла потеряться: выплаты, которые ждут блока, видны в начале истории, свежие — в `recent`.
            let waiting = n.history(&self.p, &self.bridge, 0, HISTORY).map_err(io)?;
            let sent: BTreeSet<String> = waiting.iter().filter_map(|(_, _, t)| self.own_payment(t)).chain(self.recent.iter().cloned()).collect();
            let mut nonce = self.book.payments.values().map(|p| p.nonce + 1).max().unwrap_or(0).max(a.nonce);
            for (key, d) in new.into_iter().filter(|(k, _)| !sent.contains(k)) {
                let fee = n.account(&self.bridge, d.amount).map_err(io)?.fee.max(min_fee_for_size(&self.p, TRANSFER_BASE_BYTES + key.len() as u64));
                let Some(amount) = d.amount.checked_sub(fee).filter(|x| *x > 0) else {
                    log(&format!("{key}: {} NXC не покрывает комиссию сети — пропущено", format_atoms(d.amount)));
                    self.book.debts.remove(&key);
                    continue;
                };
                let t: Tx = w.transfer_memo(&self.p, d.to, amount, fee, nonce, key.clone().into_bytes()).into();
                log(&format!("выплата {key}: {} NXC, комиссия {}", format_atoms(amount), format_atoms(fee)));
                self.book.payments.insert(key, Payment { nonce, tx: t.encode() });
                nonce += 1;
            }
            self.book.save()?;
        }
        let mut list: Vec<(&String, &Payment)> = self.book.payments.iter().filter(|(_, p)| p.nonce >= a.confirmed).collect();
        list.sort_by_key(|(_, p)| p.nonce);
        for (key, p) in list {
            let t = Tx::decode(&p.tx, self.p.max_memo_bytes as usize).map_err(|e| format!("книга: выплата {key} испорчена: {e:?}"))?;
            if p.nonce >= a.nonce
                && let Err(e) = n.send(t).map_err(io)?
            {
                return Err(format!("узел не принял выплату {key}: {e}"));
            }
        }
        Ok(())
    }

    fn step(&mut self) -> Result<(), String> {
        let mut n = NodeClient::connect(&self.p, &self.node, None).map_err(|e| format!("узел Cynix недоступен: {e}"))?;
        // Порядок важен: сначала свои прошлые выплаты из блоков, потом новые долги, потом платить.
        if !self.read_cynix(&mut n)? {
            return Ok(());
        }
        self.read_ethereum()?;
        self.pay(&mut n)
    }
}

fn run() -> Result<(), String> {
    let p = match need("--net")?.as_str() {
        "testnet" => TESTNET,
        "regtest" => REGTEST,
        _ => return Err("мост пока только для testnet и regtest: независимой проверки не было".into()),
    };
    let contract = parse_address(&need("--contract")?).ok_or("--contract: адрес с ошибкой")?;
    let bridge = nxc_crypto::wallet_keys::parse_address(&need("--bridge")?).ok_or("--bridge: адрес с ошибкой")?;
    let rpc = Rpc::new(need("--eth")?, contract);
    let want = numeric("--eth-chain")?.unwrap_or(SEPOLIA);
    let chain = rpc.chain_id()?;
    if chain == 1 || chain != want {
        return Err(format!("узел Ethereum из сети {chain}, а мост настроен на {want}"));
    }
    let threshold = rpc.read_number("threshold()")?;
    let signers = rpc.read_number("signerCount()")?;
    let signer = arg("--key").map(|f| load_key(&f)).transpose()?;
    if let Some(s) = &signer
        && !rpc.is_signer(&s.address())?
    {
        return Err(format!("{} — не хранитель этого контракта", show_address(&s.address())));
    }
    let wallet = match arg("--wallet") {
        None => None,
        Some(f) => {
            let (words, _) = nxc_wallet::read_words(&f)?;
            let w = Wallet::from_words(&p, &words, "", 0, 0).map_err(|e| format!("слова в {f}: {e:?}"))?;
            if w.public != bridge {
                return Err("--wallet: это не кошелёк моста (--bridge)".into());
            }
            Some(w)
        }
    };
    if signer.is_none() && wallet.is_none() {
        return Err("нужен --key (хранитель) или --wallet (кошелёк моста), можно оба".into());
    }
    let dir = PathBuf::from(need("--dir")?);
    std::fs::create_dir_all(dir.join("mint")).map_err(|e| format!("{}: {e}", dir.display()))?;
    let _lock = lock(&dir)?;
    let identity = format!("{}|{}|{chain}|{}", p.name, hex(&bridge), hex(&contract));
    let start = |n: &str| numeric(n)?.ok_or_else(|| format!("нужен {n}: блок, раньше которого моста не было"));
    let book = Book::open(dir.join("book.json"), &identity, start("--start-height")?.max(1), start("--eth-start")?)?;
    log(&format!("мост {}: контракт {}, подписей нужно {threshold} из {signers}", p.name, show_address(&contract)));
    let mut b = Bridge { p, node: need("--node")?, rpc, chain, depth: numeric("--eth-depth")?, bridge, book, dir, signer, wallet, seen: None, recent: BTreeSet::new() };
    let mut last = String::new();
    loop {
        // Ошибка — не повод падать: ничего не сделано, через 3 с проверим снова. Одну и ту же не повторяем в журнале.
        let e = b.step().err().unwrap_or_default();
        if e != last {
            log(if e.is_empty() { "снова в порядке" } else { &e });
            last = e;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

/// Два моста на одной папке заплатили бы дважды: папку держит один. Замок снимает система при выходе.
fn lock(dir: &Path) -> Result<std::fs::File, String> {
    let f = std::fs::File::create(dir.join("lock")).map_err(|e| e.to_string())?;
    f.try_lock().map_err(|_| format!("в папке {} уже работает мост", dir.display()))?;
    Ok(f)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let r = match a.get(1).map(String::as_str) {
        Some("keygen") => need("--key").and_then(|f| keygen(&f)),
        Some("address") => need("--key").and_then(|f| load_key(&f)).map(|s| println!("{}", show_address(&s.address()))),
        Some("combine") => combine(&a[2..]),
        Some("run") => run(),
        _ => Err("команды: keygen, address, run, combine (подробно — docs/BRIDGE.md)".into()),
    };
    if let Err(e) = r {
        eprintln!("Ошибка: {e}");
        std::process::exit(1);
    }
}
