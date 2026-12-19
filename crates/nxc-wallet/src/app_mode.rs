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
    "wallets — список кошельков устройства (J-079)",
    "wallet_add [имя] — добавить открытый кошелёк в список",
    "wallet_rename <номер> <имя>",
    "wallet_sync <номер> on|off — разрешить или запретить синхронизацию кошелька",
    "wallet_remove <номер> — убрать из списка (файл остаётся)",
    "sync_find [секунд] — найти другие устройства с этим же кошельком",
    "sync_start <номер устройства> [секунд] — согласиться и синхронизироваться (нужно согласие на обоих)",
    "sync_items — что пришло с другого устройства",
    "sync_import <номер> <пароль> — добавить пришедший кошелёк (пароль от него)",
    "market — предложения и сделки рынка (SPEC 4.5)",
    "offer_open sell|buy <сумма> [текст] — открыть предложение: сумма и залог замораживаются",
    "offer_cancel <номер> — снять своё непринятое предложение",
    "offer_take <номер> — принять предложение (вносится такой же залог)",
    "deal_done <номер> <сколько передать> — согласие закрыть сделку; совпали голоса — монеты ушли",
    "chat_send <номер> <текст> — сообщение второму участнику сделки (шифр, через узлы)",
    "chat_read <номер> — сообщения сделки (новые подтягиваются с узла)",
];

struct App {
    p: Params,
    file: String,
    node: Option<String>,
    socks: Option<String>,
    wallet: Option<Wallet>,
    /// Список кошельков устройства (J-079).
    list: std::path::PathBuf,
    /// Ключ и ящик синхронизации — из слов открытого кошелька.
    sync: Option<([u8; 32], [u8; 32])>,
    /// Кошельки, пришедшие с другого устройства: (имя, зашифрованный файл).
    received: Vec<(String, Vec<u8>)>,
    /// Ключ чата сделок — из слов открытого кошелька (J-084).
    chat: Option<x25519_dalek::StaticSecret>,
    /// Переписка по сделкам: номер → (моё ли, номер сообщения, текст).
    chats: std::collections::HashMap<[u8; 32], Vec<Message>>,
    /// Фоновая отметка «я в сети» для своих предложений (J-091); `true` — остановить.
    presence: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Номер предложения из 64 шестнадцатеричных знаков.
fn n_offers_match(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Сообщение чата: моё ли, номер, текст.
type Message = (bool, [u8; 12], String);

fn esc(s: &str) -> String {
    nxc_p2p::app::json_str(s)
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
    /// `resign` — та же транзакция с другой комиссией; `want` — нужная комиссия быстрого
    /// пути по ответу узла. Так же доходят и действия рынка (J-087).
    fn deliver(&self, t: nxc_chain::Tx, resign: &dyn Fn(&Wallet, u64) -> nxc_chain::Tx, want: &dyn Fn(&nxc_wallet::AccountInfo) -> u64) -> Result<(&'static str, u64, u64), Reply> {
        let w = self.wallet()?;
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        let start = std::time::Instant::now();
        let limit = std::time::Duration::from_secs(600);
        let Some((_, nonce, fee0)) = t.signer() else { return Err(Reply::err("bad_tx", "без подписи")) };
        let sum = if let nxc_chain::Tx::Transfer(x) = &t { x.amount } else { 0 };
        let (mut id, mut fee) = (t.id(), fee0);
        std::thread::sleep(std::time::Duration::from_secs(5));
        let mut ours = false;
        while start.elapsed() < limit {
            let mut n = self.node()?;
            let a = n.account(&w.public, sum).map_err(off)?;
            if a.confirmed > nonce {
                return Ok((if ours { "light" } else { "block" }, start.elapsed().as_secs(), fee));
            }
            let tpl = n.light_template(&self.p).map_err(off)?;
            let mine = tpl.filter(|b| b.txs.iter().any(|t| t.id() == id));
            let Some(b) = mine else {
                // Транзакции нет в заготовке: комиссия быстрого пути выросла — переподписать дороже.
                if want(&a) > fee {
                    let t = resign(w, want(&a));
                    if let Ok(Ok(())) = n.send(t.clone()) {
                        (id, fee) = (t.id(), want(&a));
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
                self.sync = Some(nxc_wallet::sync::keys(&words));
                self.chat = Some(nxc_wallet::chat::secret(&words));
                self.start_presence(&w);
                self.wallet = Some(w);
                reply
            }
            "restore" => {
                if r.args.len() < 13 {
                    return Err(Reply::err("missing_arg", "нужны 12 слов и пароль"));
                }
                let words = r.args[..12].join(" ");
                let w = self.save(&words, &r.rest(12))?;
                let reply = Reply::ok().str("address", &addr_of(&w));
                self.sync = Some(nxc_wallet::sync::keys(&words));
                self.chat = Some(nxc_wallet::chat::secret(&words));
                self.start_presence(&w);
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
                self.sync = Some(nxc_wallet::sync::keys(&words));
                self.chat = Some(nxc_wallet::chat::secret(&words));
                self.start_presence(&w);
                self.wallet = Some(w);
                reply
            }
            "lock" => {
                self.wallet = None;
                self.sync = None;
                self.chat = None;
                self.chats.clear();
                if let Some(stop) = self.presence.take() {
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                Reply::ok()
            }
            "address" => Reply::ok().str("address", &addr_of(self.wallet()?)),
            "balance" => {
                let key = self.wallet()?.public;
                let mut n = self.node()?;
                let a = n.account(&key, 0).map_err(|e| Reply::err("node_offline", &e.to_string()))?;
                // Заблокировано на рынке: свои предложения и сделки — сумма и залог (J-088).
                let locked: u64 = n.offers().unwrap_or_default().iter().filter(|(_, o)| o.owner == key && o.expires > 0).map(|(_, o)| o.amount + o.bond).sum();
                amount(amount(amount(Reply::ok(), "balance", a.balance), "maturing", a.maturing), "locked", locked).num("unlock_height", a.unlock).num("nonce", a.nonce).num("height", a.height)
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
                        let p = self.p.clone();
                        let (how, secs, paid) = self.deliver(t.into(), &|w, f| w.transfer(&p, to, sum, f, a.nonce).into(), &|a| a.light_fee)?;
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
            "wallets" | "wallet_add" | "wallet_rename" | "wallet_sync" | "wallet_remove" => self.wallets(r)?,
            "sync_find" | "sync_start" | "sync_items" | "sync_import" => self.device_sync(r)?,
            "market" | "offer_open" | "offer_cancel" | "offer_take" | "deal_done" => self.market(r)?,
            "chat_send" | "chat_read" => self.chat(r)?,
            other => return Err(Reply::err("unknown_cmd", &format!("нет команды {other}; список — help"))),
        })
    }
}

impl App {
    fn wallets(&mut self, r: &Request) -> Result<Reply, Reply> {
        use nxc_wallet::registry;
        let io = |e: std::io::Error| Reply::err("io", &e.to_string());
        let mut list = registry::load(&self.list);
        let pick = |list: &[registry::Entry]| -> Result<usize, Reply> {
            r.need(0, "номер кошелька")?.parse::<usize>().ok().filter(|n| (1..=list.len()).contains(n)).map(|n| n - 1).ok_or_else(|| Reply::err("bad_number", "нет кошелька с таким номером"))
        };
        match r.cmd.as_str() {
            "wallet_add" => {
                let address = self.wallet()?.address.to_uppercase();
                let path = std::fs::canonicalize(&self.file).unwrap_or_else(|_| self.file.clone().into());
                let n = registry::add(&self.list, &r.rest(0), &address, &path).map_err(io)?;
                return Ok(Reply::ok().num("n", n as u64 + 1));
            }
            "wallet_rename" => {
                let i = pick(&list)?;
                list[i].name = r.rest(1);
            }
            "wallet_sync" => {
                let i = pick(&list)?;
                list[i].sync = r.arg(1) != Some("off");
            }
            "wallet_remove" => {
                let i = pick(&list)?;
                list.remove(i);
            }
            _ => {}
        }
        if r.cmd != "wallets" {
            registry::save(&self.list, &list).map_err(io)?;
        }
        let current = self.wallet.as_ref().map(|w| w.address.to_uppercase()).unwrap_or_default();
        let items: Vec<String> = list
            .iter()
            .enumerate()
            .map(|(i, e)| {
                format!(
                    "{{\"n\":{},\"name\":{},\"address\":{},\"sync\":{},\"path\":{},\"exists\":{},\"current\":{}}}",
                    i + 1,
                    esc(&if e.name.is_empty() { format!("Кошелёк {}", i + 1) } else { e.name.clone() }),
                    esc(&e.address),
                    e.sync,
                    esc(&e.path.display().to_string()),
                    e.path.exists(),
                    e.address == current
                )
            })
            .collect();
        Ok(Reply::ok().raw("wallets", format!("[{}]", items.join(","))))
    }

    fn device_sync(&mut self, r: &Request) -> Result<Reply, Reply> {
        use nxc_wallet::sync::{self, Note};
        use std::time::{Duration, Instant};
        if r.cmd == "sync_items" {
            let items: Vec<String> = self.received.iter().enumerate().map(|(i, (n, _))| format!("{{\"n\":{},\"name\":{}}}", i + 1, esc(n))).collect();
            return Ok(Reply::ok().raw("items", format!("[{}]", items.join(","))));
        }
        if r.cmd == "sync_import" {
            return self.import(r);
        }
        let (key, mailbox) = self.sync.ok_or_else(|| Reply::err("locked", "кошелёк заблокирован — нужна команда unlock"))?;
        let address = self.wallet()?.address.to_uppercase();
        let list = nxc_wallet::registry::load(&self.list);
        if list.iter().any(|e| e.address == address && !e.sync) {
            return Err(Reply::err("sync_off", "для этого кошелька синхронизация выключена"));
        }
        let (my_id, my_name) = nxc_wallet::registry::device(&self.list);
        let node_addr = self.node.clone().ok_or_else(|| Reply::err("no_node", "кошелёк запущен без --node"))?;
        let off = |e: std::io::Error| Reply::err("node_offline", &format!("узел: {e}"));
        let secs = |i: usize, d: u64| r.arg(i).and_then(|s| s.parse().ok()).unwrap_or(d).min(300);
        let others = |items: Vec<Vec<u8>>| -> Vec<Note> {
            let mut v: Vec<Note> = Vec::new();
            for n in items.iter().filter_map(|d| Note::open(&key, d)).filter(|n| n.id != my_id) {
                v.retain(|x| x.id != n.id);
                v.push(n);
            }
            v
        };
        let mut n = self.node()?;
        if r.cmd == "sync_find" {
            let me = Note { id: my_id.clone(), name: my_name, want: String::new(), port: 0, addrs: vec![] };
            let until = Instant::now() + Duration::from_secs(secs(0, 3));
            let mut last_put = None::<Instant>;
            let found = loop {
                if last_put.is_none_or(|t| t.elapsed() > Duration::from_secs(20)) {
                    n.sync_put(mailbox, me.seal(&key)).map_err(off)?;
                    last_put = Some(Instant::now());
                }
                let (_, items) = n.sync_get(mailbox).map_err(off)?;
                let found = others(items);
                if !found.is_empty() || Instant::now() >= until {
                    break found;
                }
                std::thread::sleep(Duration::from_secs(1));
            };
            let list: Vec<String> = found.iter().map(|d| format!("{{\"id\":{},\"name\":{},\"wants_me\":{}}}", esc(&d.id), esc(&d.name), d.want == my_id)).collect();
            return Ok(Reply::ok().raw("devices", format!("[{}]", list.join(","))));
        }
        // sync_start: согласие этого устройства; ждём согласия того, затем прямое соединение.
        let peer_id = r.need(0, "номер устройства")?.to_string();
        let listener = std::net::TcpListener::bind("0.0.0.0:0").map_err(|e| Reply::err("io", &e.to_string()))?;
        let port = listener.local_addr().map_err(|e| Reply::err("io", &e.to_string()))?.port();
        let (you, _) = n.sync_get(mailbox).map_err(off)?;
        let mut addrs: Vec<String> = Vec::new();
        if let Some((host, _)) = you.rsplit_once(':') {
            addrs.push(host.trim_matches(['[', ']']).to_string());
        }
        if let Some(ip) = sync::local_ip(&node_addr) {
            addrs.push(ip);
        }
        addrs.push("127.0.0.1".into());
        addrs.dedup();
        let me = Note { id: my_id.clone(), name: my_name, want: peer_id.clone(), port, addrs };
        let until = Instant::now() + Duration::from_secs(secs(1, 90));
        let mut last_put = None::<Instant>;
        let peer = loop {
            if last_put.is_none_or(|t| t.elapsed() > Duration::from_secs(20)) {
                n.sync_put(mailbox, me.seal(&key)).map_err(off)?;
                last_put = Some(Instant::now());
            }
            let (_, items) = n.sync_get(mailbox).map_err(off)?;
            if let Some(p) = others(items).into_iter().find(|p| p.id == peer_id && p.want == me.id) {
                // Отметиться ещё раз: тот, кто согласился раньше, увидит наше согласие.
                n.sync_put(mailbox, me.seal(&key)).map_err(off)?;
                break p;
            }
            if Instant::now() >= until {
                return Err(Reply::err("no_answer", "другое устройство не подтвердило синхронизацию"));
            }
            std::thread::sleep(Duration::from_secs(1));
        };
        let mut s = sync::connect(&key, &me, &peer, &listener, Duration::from_secs(15)).map_err(|e| Reply::err("no_direct", &e.to_string()))?;
        // Имя передаётся вместе с адресом («адрес<TAB>имя»): так другое устройство без пароля узнаёт,
        // какие кошельки у него уже есть, и просто обновляет их имена.
        let mine: Vec<(String, Vec<u8>)> = list.iter().filter(|e| e.sync).filter_map(|e| Some((format!("{}\t{}", e.address, e.name), std::fs::read(&e.path).ok()?))).collect();
        let net = |e: std::io::Error| Reply::err("transfer", &format!("передача прервалась: {e}"));
        s.send(&sync::pack(&mine)).map_err(net)?;
        let got = sync::unpack(&s.recv().map_err(net)?).ok_or_else(|| Reply::err("transfer", "непонятные данные"))?;
        let mut list = list;
        self.received.clear();
        let mut renamed = 0u64;
        for (tag, data) in got.into_iter().filter(|(_, d)| keystore::is_encrypted(d)) {
            let (addr, name) = tag.split_once('\t').unwrap_or(("", &tag));
            match list.iter_mut().find(|e| e.address == addr && e.path.exists()) {
                Some(e) => {
                    // Имя берём, только если здесь кошелёк без имени: иначе устройства поменялись бы именами.
                    if e.name.is_empty() && !name.is_empty() {
                        e.name = name.to_string();
                        renamed += 1;
                    }
                }
                None => self.received.push((name.to_string(), data)),
            }
        }
        nxc_wallet::registry::save(&self.list, &list).map_err(|e| Reply::err("io", &e.to_string()))?;
        Ok(Reply::ok().num("renamed", renamed).str("peer", &peer.name).num("sent", mine.len() as u64).num("received", self.received.len() as u64))
    }

    /// Раз в 30 с отмечать на узлах «автор в сети» для каждого своего предложения и сделки (J-091):
    /// пока отметки нет, чужие кошельки предложение не показывают и принять его не дают.
    fn start_presence(&mut self, w: &Wallet) {
        if let Some(stop) = self.presence.take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let Some(node) = self.node.clone() else { return };
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.presence = Some(stop.clone());
        let (p, socks, kp) = (self.p.clone(), self.socks.clone(), w.keypair().clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                if let Ok(mut n) = NodeClient::connect(&p, &node, socks.as_deref())
                    && let Ok(list) = n.offers()
                {
                    for (id, _) in list.iter().filter(|(_, o)| o.owner == kp.public()) {
                        let _ = n.sync_put(nxc_wallet::chat::presence_box(id), nxc_wallet::chat::presence_note(&kp, id, now_secs()));
                    }
                }
                for _ in 0..30 {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            }
        });
    }

    fn market(&mut self, r: &Request) -> Result<Reply, Reply> {
        use nxc_crypto::wallet_keys::address;
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        let me = self.wallet()?.public;
        let mut n = self.node()?;
        if r.cmd == "market" {
            let height = n.account(&me, 0).map_err(off)?.height;
            let opt = |v: Option<u64>| v.map_or("null".to_string(), |x| esc(&format_atoms(x)));
            let since = now_secs().saturating_sub(90);
            let list = n.offers().map_err(off)?;
            let mut online = std::collections::HashMap::new();
            for (id, o) in &list {
                let on = o.owner == me || n.sync_get(nxc_wallet::chat::presence_box(id)).is_ok_and(|(_, v)| nxc_wallet::chat::is_online(&v, id, &o.owner, since));
                online.insert(*id, on);
            }
            // Чужое непринятое предложение без отметки «в сети» не показываем: сделку с ним не совершить.
            let items: Vec<String> = list
                .iter()
                .filter(|(id, o)| online[id] || o.taker.is_some_and(|t| t == me))
                .map(|(id, o)| {
                    let role = if o.owner == me { "owner" } else if o.taker == Some(me) { "taker" } else { "" };
                    let pending = o.expires == 0;
                    format!(
                        "{{\"id\":{},\"kind\":{},\"amount_nxc\":{},\"bond_nxc\":{},\"text\":{},\"owner\":{},\"taken\":{},\"role\":{},\"blocks_left\":{},\"vote_owner\":{},\"vote_taker\":{},\"pending\":{},\"secs_left\":{},\"online\":{}}}",
                        esc(&hex(id)),
                        esc(if o.kind == 0 { "sell" } else { "buy" }),
                        esc(&format_atoms(o.amount)),
                        esc(&format_atoms(o.bond)),
                        esc(&String::from_utf8_lossy(&o.text)),
                        esc(&address(&o.owner).to_uppercase()),
                        o.taker.is_some(),
                        esc(role),
                        if pending { 0 } else { o.expires.saturating_sub(height) },
                        opt(o.vote_owner),
                        opt(o.vote_taker),
                        pending,
                        if pending { 0 } else { o.expires.saturating_sub(height) * self.p.block_time_secs },
                        online[id]
                    )
                })
                .collect();
            return Ok(Reply::ok().raw("offers", format!("[{}]", items.join(","))).num("height", height));
        }
        let id = |i: usize| -> Result<[u8; 32], Reply> {
            let s = r.need(i, "номер предложения")?;
            let full = n_offers_match(s);
            full.ok_or_else(|| Reply::err("bad_offer", "номер предложения — 64 знака из команды market"))
        };
        let op = match r.cmd.as_str() {
            "offer_open" => {
                let kind = match r.need(0, "sell или buy")? {
                    "sell" => 0,
                    "buy" => 1,
                    _ => return Err(Reply::err("bad_kind", "первое слово — sell (продаю) или buy (куплю)")),
                };
                let amount = parse_amount(r.need(1, "сумма")?).ok_or_else(|| Reply::err("bad_amount", "сумма непонятна (пример: 1.5)"))?;
                NodeOp::OfferOpen { kind, amount, text: r.rest(2).into_bytes() }
            }
            "offer_cancel" => NodeOp::OfferCancel { offer: id(0)? },
            "offer_take" => {
                let offer = id(0)?;
                let owner = n.offers().map_err(off)?.into_iter().find(|(i, _)| *i == offer).map(|(_, o)| o.owner).ok_or_else(|| Reply::err("bad_offer", "такого предложения нет"))?;
                let (_, v) = n.sync_get(nxc_wallet::chat::presence_box(&offer)).map_err(off)?;
                if !nxc_wallet::chat::is_online(&v, &offer, &owner, now_secs().saturating_sub(90)) {
                    return Err(Reply::err("seller_offline", "продавец сейчас не в сети — сделку с ним не совершить"));
                }
                NodeOp::OfferTake { offer }
            }
            _ => {
                let pay = parse_amount(r.need(1, "сколько передать")?).ok_or_else(|| Reply::err("bad_amount", "сумма непонятна"))?;
                NodeOp::DealDone { offer: id(0)?, pay }
            }
        };
        let w = self.wallet()?;
        let a = n.account(&w.public, 0).map_err(off)?;
        let base = w.node_tx(&self.p, op.clone(), a.nonce);
        // В тестовой сети — сразу с доплатой быстрого пути: кошелёк сам найдёт лёгкий блок (J-087).
        // Доплата = комиссия быстрого перевода минус обычная комиссия перевода того же размера.
        let p = self.p.clone();
        let surcharge = move |a: &nxc_wallet::AccountInfo| a.light_fee.saturating_sub(nxc_consensus::fee::required_fee(&p, 0, nxc_chain::tx::TRANSFER_BASE_BYTES, 0));
        let fast = self.p.light_blocks;
        let fee = if fast { base.fee + surcharge(&a) } else { base.fee };
        let (chain_id, nonce, min) = (self.p.chain_id, a.nonce, base.fee);
        let resign = move |w: &Wallet, f: u64| -> nxc_chain::Tx { nxc_chain::NodeTx::signed(w.keypair(), chain_id, nonce, f, op.clone()).into() };
        let t = resign(w, fee);
        // Понятная причина вместо `InsufficientFunds`: сколько нужно и сколько есть.
        let locked = if let nxc_chain::Tx::Node(x) = &t && let NodeOp::OfferOpen { amount, .. } = &x.op { amount + self.p.market_bond } else { 0 };
        // Принять и голосовать покупатель может и с пустым кошельком: комиссию платит залог (J-090).
        let buyer_free = matches!(&t, nxc_chain::Tx::Node(x) if matches!(x.op, NodeOp::OfferTake { .. } | NodeOp::DealDone { .. }));
        if !buyer_free && a.balance < fee + locked {
            return Err(Reply::err(
                "not_enough_funds",
                &format!("не хватает монет: нужно {} (комиссия {}{}), на кошельке {}", format_atoms(fee + locked), format_atoms(fee), if locked > 0 { format!(" + сумма и залог {}", format_atoms(locked)) } else { String::new() }, format_atoms(a.balance)),
            ));
        }
        let offer = if let nxc_chain::Tx::Node(x) = &t { x.offer_id() } else { [0; 32] };
        let opening = matches!(&t, nxc_chain::Tx::Node(x) if matches!(x.op, NodeOp::OfferOpen { .. }));
        let sent = n.send(t.clone()).map_err(off)?;
        // Отметка «в сети» сразу: покупатели увидят предложение, не дожидаясь фоновой отметки (J-091).
        if opening && sent.is_ok() {
            let _ = n.sync_put(nxc_wallet::chat::presence_box(&offer), nxc_wallet::chat::presence_note(w.keypair(), &offer, now_secs()));
        }
        match sent {
            Ok(()) if fast => {
                let (how, secs, paid) = self.deliver(t, &resign, &|a| min + surcharge(a))?;
                Ok(amount(Reply::ok().str("offer", &hex(&offer)).str("how", how).num("seconds", secs), "fee", paid))
            }
            Ok(()) => Ok(amount(Reply::ok().str("offer", &hex(&offer)), "fee", fee)),
            Err(why) => Err(Reply::err("rejected", &format!("узел не принял: {why}"))),
        }
    }

    /// Чат сделки: опубликовать свой ключ, найти ключ второго участника, забрать и отправить сообщения.
    fn chat(&mut self, r: &Request) -> Result<Reply, Reply> {
        use nxc_wallet::chat;
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        let offer = n_offers_match(r.need(0, "номер сделки")?).ok_or_else(|| Reply::err("bad_offer", "номер сделки — 64 знака из market"))?;
        let secret = self.chat.clone().ok_or_else(|| Reply::err("locked", "кошелёк заблокирован — нужна команда unlock"))?;
        let w = self.wallet()?;
        let (me, kp) = (w.public, w.keypair().clone());
        let mut n = self.node()?;
        let o = n.offers().map_err(off)?.into_iter().find(|(id, _)| *id == offer).map(|(_, o)| o).ok_or_else(|| Reply::err("bad_offer", "такой сделки нет (закрыта или не начата)"))?;
        let peer = match o.taker {
            Some(t) if o.owner == me => t,
            Some(t) if t == me => o.owner,
            Some(_) => return Err(Reply::err("not_participant", "вы не участник этой сделки")),
            None => return Err(Reply::err("not_taken", "предложение ещё никто не принял")),
        };
        n.sync_put(chat::key_box(&offer), chat::key_note(&kp, &offer, &secret)).map_err(off)?;
        let (_, keys) = n.sync_get(chat::key_box(&offer)).map_err(off)?;
        let peer_key = chat::find_key(&keys, &offer, &peer);
        let history = self.chats.entry(offer).or_default();
        if let Some(pk) = peer_key {
            let (_, msgs) = n.sync_get(chat::msg_box(&offer, &peer)).map_err(off)?;
            for m in msgs {
                if let Some((id, text)) = chat::open(&secret, &pk, &offer, &m)
                    && !history.iter().any(|(_, x, _)| *x == id)
                {
                    history.push((false, id, text));
                }
            }
        }
        if r.cmd == "chat_send" {
            let text = r.rest(1);
            let pk = peer_key.ok_or_else(|| Reply::err("peer_offline", "второй участник ещё не открывал чат — попробуйте позже"))?;
            if text.len() > 400 {
                return Err(Reply::err("too_long", "сообщение длиннее 400 байт"));
            }
            let sealed = chat::seal(&secret, &pk, &offer, &text);
            let id: [u8; 12] = sealed[..12].try_into().expect("12 байт");
            n.sync_put(chat::msg_box(&offer, &me), sealed).map_err(off)?;
            history.push((true, id, text));
        }
        let items: Vec<String> = history.iter().map(|(mine, _, t)| format!("{{\"from\":{},\"text\":{}}}", esc(if *mine { "me" } else { "peer" }), esc(t))).collect();
        Ok(Reply::ok().bool("peer_online", peer_key.is_some()).raw("messages", format!("[{}]", items.join(","))))
    }

    fn import(&mut self, r: &Request) -> Result<Reply, Reply> {
        let i = r.need(0, "номер")?.parse::<usize>().ok().filter(|n| (1..=self.received.len()).contains(n)).ok_or_else(|| Reply::err("bad_number", "нет такого номера"))? - 1;
        let (name, data) = self.received[i].clone();
        let words = keystore::decrypt(&data, &r.rest(1)).map_err(|_| Reply::err("bad_password", "неверный пароль"))?;
        let w = Wallet::from_words(&self.p, &words, "", 0, 0).map_err(|e| Reply::err("bad_file", &format!("{e:?}")))?;
        let address = w.address.to_uppercase();
        let list = nxc_wallet::registry::load(&self.list);
        if let Some(e) = list.iter().find(|e| e.address == address && e.path.exists()) {
            return Ok(Reply::ok().bool("already", true).str("name", &e.name));
        }
        let dir = self.list.parent().map(std::path::Path::to_path_buf).unwrap_or_default().join("wallets");
        std::fs::create_dir_all(&dir).map_err(|e| Reply::err("io", &e.to_string()))?;
        let base: String = if name.is_empty() { "wallet".to_string() } else { name.clone() }.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let path = (0..).map(|k| dir.join(if k == 0 { format!("{base}.nxcw") } else { format!("{base}-{k}.nxcw") })).find(|p| !p.exists()).expect("свободное имя найдётся");
        std::fs::write(&path, &data).map_err(|e| Reply::err("io", &e.to_string()))?;
        nxc_wallet::registry::add(&self.list, &name, &address, &path).map_err(|e| Reply::err("io", &e.to_string()))?;
        Ok(Reply::ok().bool("already", false).str("name", &name).str("path", &path.display().to_string()))
    }
}

pub fn run(p: Params, file: String, node: Option<String>, socks: Option<String>, list: Option<String>) {
    let list = list.map_or_else(|| std::path::Path::new(&file).with_file_name("wallets.txt"), std::path::PathBuf::from);
    let mut app = App { p, file, node, socks, wallet: None, list, sync: None, received: Vec::new(), chat: None, chats: std::collections::HashMap::new(), presence: None };
    let stdin = std::io::stdin();
    serve("nxc-wallet", COMMANDS, stdin.lock(), std::io::stdout(), |r| Some(app.handle(r).unwrap_or_else(|e| e)));
}
