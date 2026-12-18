//! Режим `--app` кошелька: команды из окна (или терминала) по одной строке (docs/APP.md, J-050).
//! Ключ живёт в памяти только после `unlock`; пароль — только командой, не в строке запуска.

use nxc_chain::NodeOp;
use nxc_consensus::Params;
use nxc_consensus::amount::{format_atoms, parse_amount};
use nxc_crypto::wallet_keys::{new_mnemonic, parse_address};
use nxc_p2p::app::{Reply, Request, hex, serve};
use nxc_wallet::{NodeClient, Wallet, keystore};

pub const COMMANDS: &[&str] = &[
    "status",
    "create <пароль>",
    "restore <12 слов> <пароль>",
    "unlock <пароль>",
    "lock",
    "address",
    "balance",
    "fee <адрес> <сумма>",
    "send <адрес> <сумма> [комиссия]",
    "send_fast <адрес> <сумма> — перевод без ожидания майнеров: через 5 с кошелёк сам находит лёгкий блок (testnet, SPEC 3.7)",
    "node_register <ключ узла> [адрес выплат]",
    "node_exit <ключ узла>",
];

struct App {
    p: Params,
    file: String,
    node: Option<String>,
    socks: Option<String>,
    wallet: Option<Wallet>,
}

/// Сумма в ответе: атомы числом (для программы) и строка NXC (для показа).
fn amount(r: Reply, k: &str, atoms: u64) -> Reply {
    r.num(k, atoms).str(&format!("{k}_nxc"), &format_atoms(atoms))
}

impl App {
    fn node(&self) -> Result<NodeClient, Reply> {
        let addr = self.node.as_deref().ok_or_else(|| Reply::err("no_node", "кошелёк запущен без --node"))?;
        NodeClient::connect(&self.p, addr, self.socks.as_deref()).map_err(|e| Reply::err("node_offline", &format!("узел недоступен: {e}")))
    }

    /// Довести перевод до блока (SPEC 3.7): 5 с ждать обычный блок; не дождались — найти лёгкий
    /// блок самим. «Записан» — только когда узел подтвердил: транзакций счёта в блоках больше,
    /// чем nonce перевода (J-068). Если перевода нет в заготовке (комиссия быстрого перевода
    /// успела вырасти), он переподписывается с новой комиссией. Возвращает (кто: light/block, секунд, комиссия).
    fn deliver(&self, t: nxc_chain::Transfer) -> Result<(&'static str, u64, u64), Reply> {
        let w = self.wallet()?;
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        let start = std::time::Instant::now();
        let limit = std::time::Duration::from_secs(600);
        let (nonce, to, sum) = (t.nonce, t.to, t.amount);
        let (mut id, mut fee) = (t.id(), t.fee);
        std::thread::sleep(std::time::Duration::from_secs(5));
        let mut ours = false;
        while start.elapsed() < limit {
            let mut n = self.node()?;
            let a = n.account(&w.public, sum).map_err(off)?;
            if a.confirmed > nonce {
                return Ok((if ours { "light" } else { "block" }, start.elapsed().as_secs(), fee));
            }
            let tpl = n.light_template(&self.p).map_err(off)?;
            let mine = tpl.filter(|b| b.txs.iter().any(|t| matches!(t, nxc_chain::Tx::Transfer(x) if x.id() == id)));
            let Some(b) = mine else {
                // Перевода нет в заготовке: комиссия быстрого перевода выросла — переподписать дороже.
                if a.light_fee > fee {
                    let t = w.transfer(&self.p, to, sum, a.light_fee, nonce);
                    if let Ok(Ok(())) = n.send(t.clone()) {
                        (id, fee) = (t.id(), t.fee);
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
                continue;
            };
            let Some(found) = nxc_wallet::mine_light(&self.p, b, || start.elapsed() > limit) else { break };
            // Метка не раньше часов узлов: подождать, если заготовка «из будущего» (пауза после прошлого блока).
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            if found.header.timestamp > now {
                std::thread::sleep(std::time::Duration::from_secs(found.header.timestamp - now));
            }
            n.submit_block(&found).map_err(off)?;
            ours = true;
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        Err(Reply::err("timeout", "перевод не попал в блок за 10 минут"))
    }

    fn wallet(&self) -> Result<&Wallet, Reply> {
        self.wallet.as_ref().ok_or_else(|| Reply::err("locked", "кошелёк заблокирован — нужна команда unlock"))
    }

    fn save(&mut self, words: &str, password: &str) -> Result<Wallet, Reply> {
        use std::io::Write;
        if password.chars().count() < 8 {
            return Err(Reply::err("weak_password", "пароль короче 8 символов"));
        }
        let w = Wallet::from_words(&self.p, words, "", 0, 0).map_err(|e| Reply::err("bad_words", &format!("слова не подходят: {e:?}")))?;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o
            .open(&self.file)
            .map_err(|e| Reply::err("file_exists", &format!("не создать {} (уже есть?): {e}", self.file)))?;
        f.write_all(&keystore::encrypt(words, password)).map_err(|e| Reply::err("io", &e.to_string()))?;
        Ok(w)
    }

    fn handle(&mut self, r: &Request) -> Result<Reply, Reply> {
        let addr_of = |w: &Wallet| w.address.to_uppercase();
        Ok(match r.cmd.as_str() {
            "status" => Reply::ok()
                .str("network", self.p.name)
                .bool("file", std::path::Path::new(&self.file).exists())
                .bool("unlocked", self.wallet.is_some())
                .str("address", &self.wallet.as_ref().map(addr_of).unwrap_or_default()),
            "create" => {
                let words = new_mnemonic();
                let w = self.save(&words, &r.rest(0))?;
                let reply = Reply::ok().str("words", &words).str("address", &addr_of(&w));
                self.wallet = Some(w);
                reply
            }
            "restore" => {
                if r.args.len() < 13 {
                    return Err(Reply::err("missing_arg", "нужны 12 слов и пароль"));
                }
                let w = self.save(&r.args[..12].join(" "), &r.rest(12))?;
                let reply = Reply::ok().str("address", &addr_of(&w));
                self.wallet = Some(w);
                reply
            }
            "unlock" => {
                let data = std::fs::read(&self.file).map_err(|e| Reply::err("no_file", &format!("нет файла кошелька {}: {e}", self.file)))?;
                let words = if keystore::is_encrypted(&data) {
                    keystore::decrypt(&data, &r.rest(0)).map_err(|_| Reply::err("bad_password", "неверный пароль"))?
                } else if self.p.name == "mainnet" {
                    return Err(Reply::err("not_encrypted", "файл не зашифрован — в mainnet нельзя"));
                } else {
                    String::from_utf8_lossy(&data).trim().to_string()
                };
                let w = Wallet::from_words(&self.p, &words, "", 0, 0).map_err(|e| Reply::err("bad_file", &format!("слова в файле испорчены: {e:?}")))?;
                let reply = Reply::ok().str("address", &addr_of(&w));
                self.wallet = Some(w);
                reply
            }
            "lock" => {
                self.wallet = None;
                Reply::ok()
            }
            "address" => Reply::ok().str("address", &addr_of(self.wallet()?)),
            "balance" => {
                let key = self.wallet()?.public;
                let a = self.node()?.account(&key, 0).map_err(|e| Reply::err("node_offline", &e.to_string()))?;
                amount(amount(Reply::ok(), "balance", a.balance), "maturing", a.maturing).num("unlock_height", a.unlock).num("nonce", a.nonce).num("height", a.height)
            }
            "fee" | "send" | "send_fast" => {
                let fast = r.cmd == "send_fast";
                if fast && !self.p.light_blocks {
                    return Err(Reply::err("no_light", "лёгкие блоки есть только в testnet"));
                }
                let to = parse_address(r.need(0, "адрес получателя")?).ok_or_else(|| Reply::err("bad_address", "адрес получателя с ошибкой"))?;
                let sum = parse_amount(r.need(1, "сумма")?).ok_or_else(|| Reply::err("bad_amount", "сумма непонятна (пример: 1.5)"))?;
                let w = self.wallet()?;
                let mut n = self.node()?;
                let a = n.account(&w.public, sum).map_err(|e| Reply::err("node_offline", &e.to_string()))?;
                let fee = match r.arg(2) {
                    Some(f) => parse_amount(f).ok_or_else(|| Reply::err("bad_amount", "комиссия непонятна"))?,
                    None if fast => a.light_fee,
                    None => a.fee,
                };
                if r.cmd == "fee" {
                    return Ok(amount(amount(amount(Reply::ok(), "fee", fee), "fee_fast", a.light_fee), "balance", a.balance));
                }
                if sum.saturating_add(fee) > a.balance {
                    return Err(Reply::err(
                        "not_enough_funds",
                        &format!("не хватает: нужно {} + комиссия {}, есть {}", format_atoms(sum), format_atoms(fee), format_atoms(a.balance)),
                    ));
                }
                let t = w.transfer(&self.p, to, sum, fee, a.nonce);
                let id = t.id();
                match n.send(t.clone()).map_err(|e| Reply::err("node_offline", &e.to_string()))? {
                    Ok(()) if fast => {
                        let (how, secs, paid) = self.deliver(t)?;
                        amount(amount(Reply::ok().str("tx", &hex(&id)), "amount", sum), "fee", paid).str("how", how).num("seconds", secs)
                    }
                    Ok(()) => amount(amount(Reply::ok().str("tx", &hex(&id)), "amount", sum), "fee", fee),
                    Err(why) => return Err(Reply::err("rejected", &format!("узел не принял перевод: {why}"))),
                }
            }
            "node_register" | "node_exit" => {
                let node_key = parse_address(r.need(0, "ключ узла")?).ok_or_else(|| Reply::err("bad_address", "адрес ключа узла с ошибкой"))?;
                let w = self.wallet()?;
                let op = if r.cmd == "node_register" {
                    let payout = match r.arg(1) {
                        Some(a) => parse_address(a).ok_or_else(|| Reply::err("bad_address", "адрес выплат с ошибкой"))?,
                        None => w.public,
                    };
                    NodeOp::Register { node_key, payout }
                } else {
                    NodeOp::Exit { node_key }
                };
                let mut n = self.node()?;
                let a = n.account(&w.public, 0).map_err(|e| Reply::err("node_offline", &e.to_string()))?;
                let t = w.node_tx(&self.p, op, a.nonce);
                match n.send(t).map_err(|e| Reply::err("node_offline", &e.to_string()))? {
                    Ok(()) => Reply::ok(),
                    Err(why) => return Err(Reply::err("rejected", &format!("узел не принял: {why}"))),
                }
            }
            other => return Err(Reply::err("unknown_cmd", &format!("нет команды {other}; список — help"))),
        })
    }
}

pub fn run(p: Params, file: String, node: Option<String>, socks: Option<String>) {
    let mut app = App { p, file, node, socks, wallet: None };
    let stdin = std::io::stdin();
    serve("nxc-wallet", COMMANDS, stdin.lock(), std::io::stdout(), |r| Some(app.handle(r).unwrap_or_else(|e| e)));
}
