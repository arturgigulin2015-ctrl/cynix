//! Режим `--app` кошелька: команды из окна (или терминала) по одной строке (docs/APP.md, J-050).
//! Ключ живёт в памяти только после `unlock`; пароль — только командой, не в строке запуска.

use nxc_chain::NodeOp;
use nxc_consensus::Params;
use nxc_consensus::amount::{format_atoms, parse_amount};
use nxc_crypto::wallet_keys::{new_mnemonic, parse_address};
use nxc_p2p::app::{Reply, Request, hex, serve};
use crate as nxc_wallet;
use crate::{NodeClient, Wallet, keystore, sys};

pub const COMMANDS: &[&str] = &[
    "status",
    "create <пароль> — новые 12 слов",
    "create24 <пароль> — новые 24 слова (J-117)",
    "password2 <второй пароль> — перед create/create24/restore: кошелёк откроет любой из двух паролей (J-115, J-117)",
    "restore <12 или 24 слова> <пароль>",
    "unlock <пароль>",
    "unlock2 <второй пароль> — для кошелька с двумя паролями (после unlock ответ second_password, J-109)",
    "lock",
    "address",
    "balance",
    "history [ниже высоты] [сколько] [адрес] — свои переводы и награды, от новых к старым (J-093)",
    "fee <адрес> <сумма>",
    "send <адрес> <сумма> [комиссия]",
    "send_fast <адрес> <сумма> — перевод без ожидания майнеров: через 5 с кошелёк сам находит лёгкий блок (testnet, SPEC 3.7)",
    "node_register [свой адрес [адрес выплат]] — узел на адрес этого кошелька, залог 10 наград за блок (J-107)",
    "node_register_free [свой адрес [адрес выплат]] — бесплатный узел: без залога, выплаты из малой доли пула (J-118)",
    "node_exit — снять узел этого кошелька",
    "node_secret — ключ для своего узла (передаётся узлу командой node_key; человеку не показывать, J-120)",
    "wallets — список кошельков устройства (J-079)",
    "wallet_add [имя] — добавить открытый кошелёк в список",
    "wallet_rename <номер> <имя>",
    "wallet_sync <номер> on|off — разрешить или запретить синхронизацию кошелька",
    "wallet_remove <номер> — убрать из списка (файл остаётся)",
    "wallet_delete — удалить открытый кошелёк, если он ни разу не участвовал в сети (J-156)",
    "sync_find [секунд] — найти другие устройства с этим же кошельком",
    "sync_start <номер устройства> [секунд] — согласиться и синхронизироваться (нужно согласие на обоих)",
    "sync_items — что пришло с другого устройства",
    "sync_import <номер> <пароль> — добавить пришедший кошелёк (пароль от него)",
    "raffle [сумма адрес-основной-сети] — запереть монеты для розыгрыша; без аргументов — сколько уже записано (SPEC 3.9)",
    "gift_new 12|24 <пароль> — новый кошелёк основной сети для подарка к запуску: слова, адрес, файл и заявка, подписанная открытым кошельком (J-156)",
    "mature_now — забрать созревающие награды сейчас (J-097; сейчас выключено — J-098)",
    "market — предложения и сделки рынка (SPEC 4.5)",
    "offer_open sell|buy <сумма> [текст] — открыть предложение: сумма и залог замораживаются",
    "offer_cancel <номер> — снять своё непринятое предложение",
    "offer_take <номер> — принять предложение (вносится такой же залог)",
    "deal_done <номер> <сколько передать> — согласие закрыть сделку; совпали голоса — монеты ушли",
    "chat_send <номер> <текст> — сообщение второму участнику сделки (шифр, через узлы)",
    "chat_read <номер> — сообщения сделки (новые подтягиваются с узла)",
    "multi_create <сколько подписей> <адрес,адрес,…> [имя] — счёт с несколькими подписями; ваш адрес должен быть среди участников (SPEC 2.5)",
    "multi_list — счета, их баланс и запросы на подпись",
    "multi_remove <адрес счёта> — убрать из списка (деньги остаются на счёте)",
    "multi_fee <адрес счёта> <кому> <сумма>",
    "multi_pay <адрес счёта> <кому> <сумма> — запрос на перевод, сразу с вашей подписью",
    "multi_sign <номер запроса> — подписать; подписей хватило — перевод уходит в сеть",
    "vault_create <подписей: 4 или 1/2> <людей не больше, 0 — без ограничения> [название] — сейф, в который можно впускать людей (SPEC 2.6)",
    "vault_info <адрес сейфа> — что это за сейф, до заявки",
    "vault_join <адрес сейфа> [ваше имя] — попроситься в сейф",
    "vault_accept <адрес сейфа> <кто> — впустить (нужны подписи участников)",
    "vault_kick <адрес сейфа> <кто> — убрать участника (нужны подписи участников)",
    "locks — замки на монеты: свои и для вас (SPEC 2.7)",
    "lock_create <кому> <сумма> <срок: 24h или 90m> [хеш секрета] — запереть монеты; без хеша секрет делает кошелёк",
    "lock_claim <номер> <секрет> [now] — забрать запертое для вас; now — даже если срок вот-вот выйдет",
    "lock_secret <номер> — секрет, которым забрали ваш замок",
];

pub struct App {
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
    /// Переписка по сделкам: номер → сообщения по времени.
    chats: std::collections::HashMap<[u8; 32], Vec<Message>>,
    /// Фоновая отметка «я в сети» для своих предложений (J-091); `true` — остановить.
    presence: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Сколько созревало при прошлом `balance` — чтобы сказать «созрело N» (J-097).
    last_maturing: Option<u64>,
    /// Первый пароль кошелька с двумя паролями — до команды `unlock2` (J-109).
    first_password: Option<String>,
    /// Второй пароль для следующего create/create24/restore (`password2`, J-117): откроет любой из двух.
    second_password: Option<String>,
}

fn now_secs() -> u64 {
    sys::now_secs()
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

/// Сообщение чата: время, номер, моё ли, текст.
type Message = (u64, [u8; 12], bool, String);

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
        let start = sys::ticks_ms();
        let spent = || sys::ticks_ms().saturating_sub(start);
        let limit = 600_000;
        let Some((from, nonce, fee0)) = t.signer() else { return Err(Reply::err("bad_tx", "без подписи")) };
        let sum = if let nxc_chain::Tx::Transfer(x) = &t { x.amount } else { 0 };
        let (mut id, mut fee) = (t.id(), fee0);
        sys::sleep(std::time::Duration::from_secs(5));
        let mut ours = false;
        while spent() < limit {
            let mut n = self.node()?;
            let a = n.account(&from, sum).map_err(off)?;
            if a.confirmed > nonce {
                return Ok((if ours { "light" } else { "block" }, spent() / 1_000, fee));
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
                sys::sleep(std::time::Duration::from_secs(2));
                continue;
            };
            let Some(found) = nxc_wallet::mine_light(&self.p, b, || spent() > limit) else { break };
            // Метка не раньше часов узлов: подождать, если заготовка «из будущего» (пауза после прошлого блока).
            let now = sys::now_secs();
            if found.header.timestamp > now {
                sys::sleep(std::time::Duration::from_secs(found.header.timestamp - now));
            }
            n.submit_block(&found).map_err(off)?;
            ours = true;
            sys::sleep(std::time::Duration::from_secs(2));
        }
        Err(Reply::err("timeout", "перевод не попал в блок за 10 минут"))
    }

    fn wallet(&self) -> Result<&Wallet, Reply> {
        self.wallet.as_ref().ok_or_else(|| Reply::err("locked", "кошелёк заблокирован — нужна команда unlock"))
    }

    /// Слова под паролем (или под любым из двух, если задан `password2`) — содержимое файла кошелька.
    fn seal(&mut self, words: &str, password: &str) -> Result<Vec<u8>, Reply> {
        if password.chars().count() < 8 || self.second_password.as_ref().is_some_and(|p| p.chars().count() < 8) {
            return Err(Reply::err("weak_password", "пароль короче 8 символов"));
        }
        // Второй пароль задан командой `password2` — файл откроет любой из двух (NXCW3, J-115).
        Ok(match self.second_password.take() {
            Some(second) => keystore::encrypt_either(words, password, &second),
            None => keystore::encrypt(words, password),
        })
    }

    fn save(&mut self, words: &str, password: &str) -> Result<Wallet, Reply> {
        let w = Wallet::from_words(&self.p, words, "", 0, 0).map_err(|e| Reply::err("bad_words", &format!("слова не подходят: {e:?}")))?;
        let bytes = self.seal(words, password)?;
        sys::create_new(std::path::Path::new(&self.file), &bytes).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                return Reply::err("file_exists", &format!("файл {} уже есть", self.file));
            }
            Reply::err("io", &format!("не создать {}: {e}", self.file))
        })?;
        Ok(w)
    }

    pub fn handle(&mut self, r: &Request) -> Result<Reply, Reply> {
        let addr_of = |w: &Wallet| w.address.to_uppercase();
        Ok(match r.cmd.as_str() {
            "status" => Reply::ok()
                .str("network", self.p.name)
                .bool("file", sys::exists(std::path::Path::new(&self.file)))
                .bool("unlocked", self.wallet.is_some())
                .str("address", &self.wallet.as_ref().map(addr_of).unwrap_or_default()),
            "password2" => {
                let second = r.rest(0);
                if second.chars().count() < 8 {
                    return Err(Reply::err("weak_password", "второй пароль короче 8 символов"));
                }
                self.second_password = Some(second);
                Reply::ok()
            }
            "create" | "create24" => {
                let words = if r.cmd == "create24" { nxc_crypto::wallet_keys::new_mnemonic_24() } else { new_mnemonic() };
                let w = self.save(&words, &r.rest(0))?;
                let reply = Reply::ok().str("words", &words).str("address", &addr_of(&w));
                self.sync = Some(nxc_wallet::sync::keys(&words));
                self.chat = Some(nxc_wallet::chat::secret(&words));
                self.start_presence(&w);
                self.wallet = Some(w);
                reply
            }
            "restore" => {
                // 12 или 24 слова (J-117): 24 — если первые 24 слова сходятся по контрольной сумме.
                let n = if r.args.len() >= 25 && Wallet::from_words(&self.p, &r.args[..24].join(" "), "", 0, 0).is_ok() { 24 } else { 12 };
                if r.args.len() <= n {
                    return Err(Reply::err("missing_arg", "нужны 12 или 24 слова и пароль"));
                }
                let words = r.args[..n].join(" ");
                let w = self.save(&words, &r.rest(n))?;
                let reply = Reply::ok().str("address", &addr_of(&w));
                self.sync = Some(nxc_wallet::sync::keys(&words));
                self.chat = Some(nxc_wallet::chat::secret(&words));
                self.start_presence(&w);
                self.wallet = Some(w);
                reply
            }
            "unlock" | "unlock2" => {
                let data = sys::read(std::path::Path::new(&self.file)).map_err(|e| Reply::err("no_file", &format!("нет файла кошелька {}: {e}", self.file)))?;
                // Два пароля (J-109): `unlock <первый>` → ответ `second_password` → `unlock2 <второй>`.
                let words = if keystore::needs_two(&data) {
                    if r.cmd == "unlock" {
                        self.first_password = Some(r.rest(0));
                        return Err(Reply::err("second_password", "у этого кошелька два пароля — нужен второй: unlock2 <второй пароль>"));
                    }
                    let first = self.first_password.take().ok_or_else(|| Reply::err("missing_arg", "сначала unlock <первый пароль>"))?;
                    keystore::decrypt_two(&data, &first, &r.rest(0)).map_err(|_| Reply::err("bad_password", "неверный пароль (первый или второй)"))?
                } else if keystore::is_encrypted(&data) {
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
                self.close();
                Reply::ok()
            }
            "address" => Reply::ok().str("address", &addr_of(self.wallet()?)),
            "balance" => {
                let key = self.wallet()?.public;
                let mut n = self.node()?;
                let a = n.account(&key, 0).map_err(|e| Reply::err("node_offline", &e.to_string()))?;
                // Заблокировано на рынке: свои предложения и сделки — сумма и залог (J-088).
                let locked: u64 = n.offers().unwrap_or_default().iter().filter(|(_, o)| o.owner == key && o.expires > 0).map(|(_, o)| o.amount + o.bond).sum::<u64>()
                    + n.locks(&key).map_or(0, |(_, l)| l.iter().filter(|(_, l)| l.owner == key).map(|(_, l)| l.amount).sum());
                // «Созрело с прошлого раза»: созревающих стало меньше — разница стала доступна (J-097).
                // Если за это время пришли новые награды, число будет чуть меньше настоящего.
                let just = self.last_maturing.map_or(0, |prev| prev.saturating_sub(a.maturing));
                self.last_maturing = Some(a.maturing);
                amount(amount(amount(amount(Reply::ok(), "balance", a.balance), "maturing", a.maturing), "locked", locked), "just_matured", just).num("unlock_height", a.unlock).num("nonce", a.nonce).num("height", a.height)
            }
            "history" => {
                let key = match r.arg(2) {
                    Some(a) => parse_address(a).ok_or_else(|| Reply::err("bad_address", "адрес с ошибкой"))?,
                    None => self.wallet()?.public,
                };
                let before = r.arg(0).and_then(|v| v.parse().ok()).unwrap_or(0);
                let limit = r.arg(1).and_then(|v| v.parse().ok()).unwrap_or(50);
                let mut n = self.node()?;
                let height = n.account(&key, 0).map_err(|e| Reply::err("node_offline", &e.to_string()))?.height;
                let list = n.history(&self.p, &key, before, limit).map_err(|_| Reply::err("node_old", "узел не умеет отдавать историю — его нужно обновить"))?;
                let maturity = self.p.coinbase_maturity;
                let rows = list
                    .iter()
                    // «Забрать созревающее» — пустые переводы себе без комиссии; в истории не нужны (J-097).
                    .filter(|(_, _, t)| !matches!(t, nxc_chain::Tx::Transfer(x) if x.from == x.to && x.amount == 0 && x.fee == 0))
                    .map(|(h, ts, t)| {
                        let entry = nxc_wallet::history_entry(&key, t);
                        // Награда блока h доступна после блока h + созревание − 1 (её зачисляют в конце того блока).
                        let maturing = entry.kind == "reward" && h + maturity > height + 1;
                        // Созревшая награда стоит там, где деньги стали доступны (блок h + созревание − 1),
                        // а не где блок найден: так рядом видно, откуда баланс вырос (J-097).
                        let at = if entry.kind == "reward" && !maturing { h + maturity - 1 } else { *h };
                        nxc_wallet::HistoryRow { height: at, from_height: at, time: *ts, tx: t.id(), entry, maturing, count: 1 }
                    })
                    .collect::<Vec<_>>();
                let mut rows = rows;
                // Ждущие (высота 0) — сверху, дальше от новых к старым.
                rows.sort_by_key(|r| std::cmp::Reverse(if r.height == 0 { u64::MAX } else { r.height }));
                // Награды подряд — одной строкой (J-094); `count` — сколько блоков в ней.
                let items: Vec<String> = nxc_wallet::group_rewards(rows)
                    .iter()
                    .map(|r| {
                        let e = &r.entry;
                        let mut x = amount(amount(Reply::ok().str("kind", e.kind), "amount", e.amount), "fee", e.fee).num("height", r.height).num("time", r.time).str("tx", &hex(&r.tx)).bool("pending", r.height == 0).num("count", r.count).num("from_height", r.from_height);
                        if let Some(p) = e.peer {
                            x = x.str("peer", &nxc_crypto::wallet_keys::address(&p).to_uppercase());
                        }
                        if e.kind == "reward" {
                            // `matured` — награда созрела на этой высоте: тут баланс и вырос (J-099).
                            x = x.bool("maturing", r.maturing).bool("matured", !r.maturing);
                        }
                        x.object()
                    })
                    .collect();
                // `next` — откуда листать дальше (0 — больше нет).
                let next = if list.len() < usize::from(limit) { 0 } else { list.last().map_or(0, |x| x.0) };
                Reply::ok().num("height", height).num("next", next).raw("items", format!("[{}]", items.join(",")))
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
            "node_register" | "node_register_free" | "node_exit" => {
                // Ключ узла — адрес этого кошелька (J-107); вписывать его не нужно. Старый вид
                // `node_register <свой адрес> [выплаты]` тоже понимается.
                let w = self.wallet()?;
                let node_key = w.public;
                let mut args: Vec<[u8; 32]> = Vec::new();
                for a in &r.args {
                    args.push(parse_address(a).ok_or_else(|| Reply::err("bad_address", "адрес с ошибкой"))?);
                }
                // Первым словом может быть только свой адрес: чужой адрес не превратится тихо в «адрес выплат».
                if args.first().is_some_and(|k| *k != node_key) {
                    return Err(Reply::err("not_own_key", "узел регистрируется только на адрес этого кошелька"));
                }
                let op = if r.cmd != "node_exit" {
                    let payout = match args.as_slice() {
                        [] => w.public,
                        [_, p, ..] => *p,
                        _ => w.public,
                    };
                    if r.cmd == "node_register_free" { NodeOp::RegisterFree { node_key, payout } } else { NodeOp::Register { node_key, payout } }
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
            "wallets" | "wallet_add" | "wallet_rename" | "wallet_sync" | "wallet_remove" | "wallet_delete" => self.wallets(r)?,
            "sync_find" | "sync_start" | "sync_items" | "sync_import" => self.device_sync(r)?,
            "market" | "offer_open" | "offer_cancel" | "offer_take" | "deal_done" => self.market(r)?,
            "chat_send" | "chat_read" => self.chat(r)?,
            "multi_create" | "multi_list" | "multi_remove" | "multi_fee" | "multi_pay" | "multi_sign" => self.multi(r)?,
            "vault_create" | "vault_info" | "vault_join" | "vault_accept" | "vault_kick" => self.vault(r)?,
            "locks" | "lock_create" | "lock_claim" | "lock_secret" => self.lock(r)?,
            // Слова новые (J-156): тестовые человек мог показать кому угодно. Файл сохраняет страница — он для другой сети.
            "gift_new" => {
                self.wallet()?;
                let words = if r.arg(0) == Some("24") { nxc_crypto::wallet_keys::new_mnemonic_24() } else { new_mnemonic() };
                let file = self.seal(&words, &r.rest(1))?;
                let main = Wallet::from_words(&nxc_consensus::params::MAINNET, &words, "", 0, 0).map_err(|e| Reply::err("bad_words", &format!("{e:?}")))?;
                Reply::ok()
                    .str("words", &words)
                    .str("address", &addr_of(&main))
                    .str("file", &file.iter().map(|b| format!("{b:02x}")).collect::<String>())
                    .str("claim", &nxc_wallet::gift::claim(self.wallet()?.keypair(), &main.public))
            }
            "raffle" => self.raffle(r)?,
            "mature_now" => self.mature_now()?,
            // Для своего узла (J-120): лаунчер/окно передают это узлу командой `node_key`, по каналу
            // между своими программами; человеку не показывается.
            "node_secret" => Reply::ok().str("secret", &self.wallet()?.secret_hex()),
            other => return Err(Reply::err("unknown_cmd", &format!("нет команды {other}; список — help"))),
        })
    }
}

impl App {
    fn close(&mut self) {
        self.wallet = None;
        self.sync = None;
        self.chat = None;
        self.chats.clear();
        if let Some(stop) = self.presence.take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Был ли открытый кошелёк хоть в одной операции. До запуска сети их быть не может.
    fn used(&self) -> Result<bool, Reply> {
        if !self.p.launched(now_secs()) {
            return Ok(false);
        }
        let (key, off) = (self.wallet()?.public, |e: std::io::Error| Reply::err("node_offline", &e.to_string()));
        let mut n = self.node()?;
        let a = n.account(&key, 0).map_err(off)?;
        // Узел без блоков просто ещё не знает о кошельке (J-156).
        if a.height == 0 {
            return Err(Reply::err("node_offline", "узел ещё не загрузил цепь"));
        }
        Ok(a.nonce > 0 || a.balance > 0 || a.maturing > 0 || !n.history(&self.p, &key, 0, 1).map_err(off)?.is_empty() || !n.locks(&key).map_err(off)?.1.is_empty())
    }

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
                let path = sys::full_path(&self.file);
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
            "wallet_delete" => {
                let address = self.wallet()?.address.to_uppercase();
                if self.used()? {
                    return Err(Reply::err("wallet_used", "кошелёк уже участвовал в сети — удалить нельзя"));
                }
                sys::discard(std::path::Path::new(&self.file)).map_err(io)?;
                list.retain(|e| e.address != address);
                self.close();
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
                    sys::exists(&e.path),
                    e.address == current
                )
            })
            .collect();
        Ok(Reply::ok().raw("wallets", format!("[{}]", items.join(","))))
    }

    fn device_sync(&mut self, r: &Request) -> Result<Reply, Reply> {
        use nxc_wallet::sync::{self, Note};
        use std::time::{Duration, Instant};
        if sys::is_web() {
            return Err(Reply::err("not_in_browser", "синхронизация устройств есть только в программе"));
        }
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
        self.chats.clear(); // открыт другой кошелёк — переписка прежнего не его
        if let Some(stop) = self.presence.take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if sys::is_web() {
            return; // на странице нет фоновых потоков
        }
        let Some(node) = self.node.clone() else { return };
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.presence = Some(stop.clone());
        let (p, socks, kp, chat) = (self.p.clone(), self.socks.clone(), w.keypair().clone(), self.chat.clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                if let Ok(mut n) = NodeClient::connect(&p, &node, socks.as_deref())
                    && let Ok(list) = n.offers()
                {
                    for (id, _) in list.iter().filter(|(_, o)| o.owner == kp.public()) {
                        let _ = n.sync_put(nxc_wallet::chat::presence_box(id), nxc_wallet::chat::presence_note(&kp, id, now_secs()));
                    }
                    // Ключ чата — для каждой своей сделки заранее: собеседник сможет писать, даже
                    // если мы ещё не открывали чат или уже вышли (J-127). Повтор узел не пересылает.
                    if let Some(secret) = &chat {
                        let me = kp.public();
                        let keys: Vec<_> = list.iter().filter(|(_, o)| o.owner == me || o.taker == Some(me)).map(|(id, _)| nxc_wallet::chat::key_note(&kp, id, secret, now_secs())).collect();
                        if !keys.is_empty() && n.chat_put(&keys).is_ok() {
                            let _ = n.account(&me, 0); // дождаться, пока узел дочитает, — потом закрыть связь
                        }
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

    /// Награды созревают с высотой сети, а не со временем. Без майнеров высота стоит — кошелёк
    /// сам двигает её лёгкими блоками: в каждом — перевод самому себе на 0 без комиссии (так
    /// можно только тому, у кого есть созревающие награды; пустой лёгкий блок сеть не принимает —
    /// защита от спама). Наград за лёгкие блоки нет, платить ничего не нужно.
    /// Созревает и у всех остальных — высота у сети общая (J-097).
    fn mature_now(&self) -> Result<Reply, Reply> {
        if !self.p.light_blocks || !self.p.light_claim {
            return Err(Reply::err("disabled", "функция выключена в этой сети"));
        }
        let w = self.wallet()?;
        let me = w.public;
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        let start = self.node()?.account(&me, 0).map_err(off)?;
        if start.maturing == 0 {
            return Err(Reply::err("nothing_maturing", "созревающих наград нет"));
        }
        let (mut blocks, mut fees) = (0u64, 0u64);
        // Не больше, чем нужно наградам созреть (+ запас): майнеры могут найти блоки параллельно.
        for _ in 0..self.p.coinbase_maturity + 5 {
            let mut n = self.node()?;
            let a = n.account(&me, 1).map_err(off)?;
            if a.maturing == 0 {
                break;
            }
            let t = w.transfer(&self.p, me, 0, 0, a.nonce);
            match n.send(t.clone()).map_err(off)? {
                Ok(()) => {}
                Err(why) => return Err(Reply::err("rejected", &format!("узел не принял: {why}"))),
            }
            let (p, nonce) = (self.p.clone(), a.nonce);
            let (_, _, paid) = self.deliver(t.into(), &|w, f| w.transfer(&p, me, 0, f, nonce).into(), &|_| 0)?;
            blocks += 1;
            fees += paid;
        }
        let end = self.node()?.account(&me, 0).map_err(off)?;
        let got = end.balance.saturating_add(fees).saturating_sub(start.balance);
        Ok(amount(amount(amount(Reply::ok().num("blocks", blocks), "matured", got), "fees", fees), "maturing", end.maturing))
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
        n.chat_put(&[chat::key_note(&kp, &offer, &secret, now_secs())]).map_err(off)?;
        let mut notes = chat::verified(&n.chat_get(offer).map_err(off)?, &offer);
        let peer_key = chat::find_key(&notes, &peer);
        if r.cmd == "chat_send" {
            let text = r.rest(1);
            let pk = peer_key.ok_or_else(|| Reply::err("peer_offline", "второй участник ещё не заходил в кошелёк после начала сделки — попробуйте позже"))?;
            if text.is_empty() || text.len() > chat::MAX_TEXT {
                return Err(Reply::err("too_long", "сообщение — от 1 до 400 байт"));
            }
            let note = chat::seal(&kp, &secret, &pk, &offer, now_secs(), &text);
            n.chat_put(std::slice::from_ref(&note)).map_err(off)?;
            notes = chat::verified(&n.chat_get(offer).map_err(off)?, &offer);
            if !notes.contains(&note) {
                return Err(Reply::err("not_stored", &format!("узел не принял сообщение: не больше {} в минуту; проверьте и часы компьютера", self.p.chat_per_minute)));
            }
        }
        // Своё и чужое — с узла: переписка цела и после перезапуска кошелька. Уже прочитанное
        // остаётся в памяти, даже если на узлах срок вышел.
        let history = self.chats.entry(offer).or_default();
        for m in notes.iter().filter(|m| m.kind == nxc_p2p::chat::MESSAGE && (m.from == me || m.from == peer)) {
            let mine = m.from == me;
            if let Some((id, text)) = peer_key.and_then(|pk| chat::open(&secret, &pk, m, mine))
                && !history.iter().any(|(_, x, _, _)| *x == id)
            {
                history.push((m.time, id, mine, text));
            }
        }
        history.sort_by_key(|(t, ..)| *t);
        let bytes: u64 = notes.iter().filter(|m| m.kind == nxc_p2p::chat::MESSAGE && m.from == me).map(|m| m.data.len() as u64).sum();
        let items: Vec<String> = history.iter().map(|(time, _, mine, t)| format!("{{\"from\":{},\"text\":{},\"time\":{time}}}", esc(if *mine { "me" } else { "peer" }), esc(t))).collect();
        Ok(Reply::ok().bool("peer_online", peer_key.is_some()).num("my_bytes", bytes).num("keep_secs", self.p.chat_ttl(bytes)).raw("messages", format!("[{}]", items.join(","))))
    }

    /// Счета с несколькими подписями (SPEC 2.5). Узел только передаёт запросы: состав, подписи и
    /// получателя кошелёк проверяет сам.
    fn multi(&self, r: &Request) -> Result<Reply, Reply> {
        use nxc_wallet::multi;
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        let old = |_| Reply::err("node_old", "узел не умеет счета с несколькими подписями — его нужно обновить");
        let show = |k: &[u8; 32]| nxc_crypto::wallet_keys::address(k).to_uppercase();
        let addr = |s: &str| parse_address(s).ok_or_else(|| Reply::err("bad_address", "адрес с ошибкой"));
        let file = self.list.with_file_name("multi.txt");
        let w = self.wallet()?;
        let me = w.public;
        match r.cmd.as_str() {
            "multi_create" => {
                let need = r.need(0, "сколько подписей нужно")?.parse().unwrap_or(0);
                let m = multi::parse_members(need, r.need(1, "адреса участников через запятую")?)
                    .ok_or_else(|| Reply::err("bad_members", &format!("нужны от 2 до {} разных верных адресов, подписей — не больше, чем участников", nxc_chain::tx::MAX_MULTI_KEYS)))?;
                if !m.keys.contains(&me) {
                    return Err(Reply::err("not_member", "среди участников нет адреса этого кошелька"));
                }
                // Участник — всегда обычный кошелёк: адрес другого такого счёта подписать не сможет.
                if !m.keys.iter().all(nxc_crypto::is_key) {
                    return Err(Reply::err("bad_members", "участником может быть только обычный кошелёк"));
                }
                let a = m.address();
                multi::add(&file, &r.rest(2), m).map_err(|e| Reply::err("io", &e.to_string()))?;
                Ok(Reply::ok().str("address", &show(&a)))
            }
            "multi_remove" => {
                multi::remove(&file, &addr(r.need(0, "адрес счёта")?)?).map_err(|e| Reply::err("io", &e.to_string()))?;
                Ok(Reply::ok())
            }
            "multi_list" => {
                let mut n = self.node()?;
                let requests: Vec<_> = n.requests(&self.p, &me).map_err(old)?.into_iter().filter(|(_, t)| t.chain_id == self.p.chain_id).collect();
                let mut vaults: Vec<(bool, multi::Vault)> = multi::load(&file, &me).into_iter().map(|v| (true, v)).collect();
                // Другой участник уже создал счёт и просит подпись — показать, даже если здесь его не вписывали.
                for (_, t) in &requests {
                    if let Some(m) = t.as_multi().filter(|m| m.keys.contains(&me))
                        && !vaults.iter().any(|(_, v)| v.multi.address() == t.from)
                    {
                        vaults.push((false, multi::Vault { name: String::new(), multi: nxc_chain::Multi { sigs: vec![], ..m.clone() } }));
                    }
                }
                let mut items = Vec::new();
                for (saved, v) in vaults {
                    let account = v.multi.address();
                    let a = n.account(&account, 0).map_err(off)?;
                    let mut open: Vec<_> = requests.iter().filter(|(_, t)| t.from == account && t.nonce >= a.confirmed).collect();
                    open.sort_by_key(|(seen, t)| (*seen, t.request_id()));
                    let rows: Vec<String> = open.iter().map(|(seen, t)| self.request_row(&me, *seen, t, v.multi.need.into())).collect();
                    let members: Vec<String> = v.multi.keys.iter().map(|k| esc(&show(k))).collect();
                    items.push(
                        amount(amount(Reply::ok().str("address", &show(&account)).str("name", &v.name).bool("saved", saved).num("need", u64::from(v.multi.need)), "balance", a.balance), "maturing", a.maturing)
                            .raw("members", format!("[{}]", members.join(",")))
                            .raw("requests", format!("[{}]", rows.join(",")))
                            .object(),
                    );
                }
                let (list, joins) = n.vaults(&me).map_err(old)?;
                for (account, v) in list {
                    let a = n.account(&account, 0).map_err(off)?;
                    let need = Self::vault_need(&v);
                    let mut open: Vec<_> = requests.iter().filter(|(_, t)| t.from == account && t.nonce >= a.confirmed).collect();
                    open.sort_by_key(|(seen, t)| (*seen, t.request_id()));
                    let rows: Vec<String> = open.iter().map(|(seen, t)| self.request_row(&me, *seen, t, need)).collect();
                    let mut asks: Vec<_> = joins.iter().filter(|j| j.vault == account).collect();
                    asks.sort_by_key(|j| (j.time, j.key));
                    let asks: Vec<String> = asks.iter().map(|j| Reply::ok().str("key", &show(&j.key)).str("name", &j.name).num("time", j.time).object()).collect();
                    let members: Vec<String> = v.members.iter().map(|k| esc(&show(k))).collect();
                    items.push(
                        amount(Self::vault_reply(&account, &v), "balance", a.balance)
                            .bool("saved", true)
                            .bool("waiting", !v.has(&me))
                            .raw("members", format!("[{}]", members.join(",")))
                            .raw("requests", format!("[{}]", rows.join(",")))
                            .raw("joins", format!("[{}]", asks.join(",")))
                            .object(),
                    );
                }
                Ok(Reply::ok().str("me", &show(&me)).raw("items", format!("[{}]", items.join(","))))
            }
            "multi_fee" | "multi_pay" => {
                let account = addr(r.need(0, "адрес счёта")?)?;
                let to = addr(r.need(1, "адрес получателя")?)?;
                let sum = parse_amount(r.need(2, "сумма")?).filter(|s| *s > 0).ok_or_else(|| Reply::err("bad_amount", "сумма непонятна (пример: 1.5)"))?;
                let mut n = self.node()?;
                if let Some(v) = n.vaults(&account).map_err(old)?.0.into_iter().map(|(_, v)| v).next() {
                    let act = nxc_chain::VaultAct::Pay;
                    let (fee, balance, _) = self.vault_fee(&mut n, &account, &v, &act, sum)?;
                    if r.cmd == "multi_fee" {
                        return Ok(amount(amount(Reply::ok(), "fee", fee), "balance", balance));
                    }
                    return self.vault_act(n, account, &v, act, to, sum);
                }
                let known = multi::load(&file, &me).into_iter().map(|v| v.multi).find(|m| m.address() == account);
                let m = match known {
                    Some(m) => m,
                    None => n.requests(&self.p, &me).map_err(old)?.into_iter().find(|(_, t)| t.from == account).and_then(|(_, t)| t.as_multi().cloned()).filter(|m| m.keys.contains(&me)).ok_or_else(|| Reply::err("bad_account", "такого счёта нет в списке"))?,
                };
                let a = n.account(&account, sum).map_err(off)?;
                // Комиссию после подписей не изменить, поэтому она сразу за весь размер и с запасом
                // на срочность: иначе подписи пришлось бы собирать заново.
                let size = nxc_consensus::fee::min_fee_for_size(&self.p, m.full_size());
                let fee = if a.light_fee > 0 { a.light_fee + size } else { a.fee.max(size) };
                if r.cmd == "multi_fee" {
                    return Ok(amount(amount(Reply::ok(), "fee", fee), "balance", a.balance));
                }
                if sum.saturating_add(fee) > a.balance {
                    return Err(Reply::err("not_enough_funds", &format!("на счёте не хватает: нужно {} + комиссия {}, есть {}", format_atoms(sum), format_atoms(fee), format_atoms(a.balance))));
                }
                let mut t = nxc_chain::Transfer::multi(m, self.p.chain_id, a.nonce, fee, to, sum, vec![]);
                if n.requests(&self.p, &account).map_err(old)?.iter().any(|(_, x)| x.request_id() == t.request_id()) {
                    return Err(Reply::err("same_request", "такой же запрос уже ждёт подписей"));
                }
                t.add_signature(w.keypair());
                let need = t.as_multi().map_or(0, |m| u64::from(m.need));
                self.multi_step(n, t, need)
            }
            _ => {
                let id = n_offers_match(r.need(0, "номер запроса")?).ok_or_else(|| Reply::err("bad_request", "номер запроса — 64 знака из multi_list"))?;
                let mut n = self.node()?;
                let mut t = n.requests(&self.p, &me).map_err(old)?.into_iter().map(|(_, t)| t).find(|t| t.request_id() == id && t.chain_id == self.p.chain_id).ok_or_else(|| Reply::err("bad_request", "такого запроса уже нет: выполнен или истёк"))?;
                // Узел убирает выполненное раз в несколько секунд — за это время его не подписать снова.
                if t.nonce < n.account(&t.from, 0).map_err(off)?.confirmed {
                    return Err(Reply::err("bad_request", "этот запрос уже выполнен"));
                }
                let need = match t.as_multi() {
                    Some(m) => m.keys.contains(&me).then_some(u64::from(m.need)),
                    None => n.vaults(&t.from).map_err(old)?.0.into_iter().find(|(_, v)| v.has(&me)).map(|(_, v)| Self::vault_need(&v)),
                };
                let need = need.ok_or_else(|| Reply::err("not_member", "этот кошелёк не участник счёта"))?;
                t.add_signature(w.keypair());
                self.multi_step(n, t, need)
            }
        }
    }

    /// Строка запроса на подпись для окна. `act`: pay, add, remove — у двух последних `to` — человек.
    fn request_row(&self, me: &[u8; 32], seen: u64, t: &nxc_chain::Transfer, need: u64) -> String {
        let show = |k: &[u8; 32]| nxc_crypto::wallet_keys::address(k).to_uppercase();
        let who = t.signers();
        let act = match t.as_vault().map(|v| &v.act) {
            Some(nxc_chain::VaultAct::Add(_)) => "add",
            Some(nxc_chain::VaultAct::Remove) => "remove",
            _ => "pay",
        };
        amount(amount(Reply::ok().str("id", &hex(&t.request_id())).str("act", act).str("to", &show(&t.to)), "amount", t.amount), "fee", t.fee)
            .str("memo", &String::from_utf8_lossy(&t.memo))
            .num("signed", who.len() as u64)
            .bool("signed_by_me", who.contains(me))
            .bool("ready", who.len() as u64 >= need)
            .raw("signers", format!("[{}]", who.iter().map(|k| esc(&show(k))).collect::<Vec<_>>().join(",")))
            .num("time", seen)
            .num("expires", seen + self.p.multi_ttl_secs)
            .object()
    }

    fn vault_need(v: &nxc_state::Vault) -> u64 {
        nxc_consensus::vault::Rule { n: v.rule.0, of: v.rule.1 }.need(v.members.len() as u64)
    }

    fn vault_reply(account: &[u8; 32], v: &nxc_state::Vault) -> Reply {
        let rule = if v.rule.1 == 0 { v.rule.0.to_string() } else { format!("{}/{}", v.rule.0, v.rule.1) };
        Reply::ok()
            .str("address", &nxc_crypto::wallet_keys::address(account).to_uppercase())
            .bool("open", true)
            .str("name", &String::from_utf8_lossy(&v.name))
            .str("rule", &rule)
            .num("max", u64::from(v.max))
            .num("people", v.members.len() as u64)
            .num("need", Self::vault_need(v))
    }

    /// Комиссия действия сейфа: за весь размер с нужными подписями и с запасом на срочность.
    /// Возвращает (комиссия, баланс сейфа, следующий номер).
    fn vault_fee(&self, n: &mut NodeClient, account: &[u8; 32], v: &nxc_state::Vault, act: &nxc_chain::VaultAct, sum: u64) -> Result<(u64, u64, u64), Reply> {
        let a = n.account(account, sum).map_err(|e| Reply::err("node_offline", &e.to_string()))?;
        let size = nxc_consensus::fee::min_fee_for_size(&self.p, nxc_chain::VaultAuth::full_size(act, Self::vault_need(v)));
        Ok((if a.light_fee > 0 { a.light_fee + size } else { a.fee.max(size) }, a.balance, a.nonce))
    }

    /// Новое действие сейфа с нашей подписью. Такое же (тот же человек) уже ждёт — подписать его.
    fn vault_act(&self, mut n: NodeClient, account: [u8; 32], v: &nxc_state::Vault, act: nxc_chain::VaultAct, to: [u8; 32], sum: u64) -> Result<Reply, Reply> {
        let w = self.wallet()?;
        if !v.has(&w.public) {
            return Err(Reply::err("not_member", "этот кошелёк не участник сейфа"));
        }
        let (fee, balance, nonce) = self.vault_fee(&mut n, &account, v, &act, sum)?;
        let waiting = n.requests(&self.p, &account).map_err(|e| Reply::err("node_offline", &e.to_string()))?;
        let same = waiting.into_iter().map(|(_, t)| t).find(|t| t.nonce == nonce && t.to == to && t.amount == sum && t.as_vault().is_some_and(|x| x.act == act));
        let mut t = match same {
            Some(t) if act == nxc_chain::VaultAct::Pay && t.signers().contains(&w.public) => return Err(Reply::err("same_request", "такой же запрос уже ждёт подписей")),
            Some(t) => t,
            None if sum.saturating_add(fee) > balance => {
                return Err(Reply::err("not_enough_funds", &format!("в сейфе не хватает: нужно {} + комиссия {}, есть {}", format_atoms(sum), format_atoms(fee), format_atoms(balance))));
            }
            None => nxc_chain::Transfer::vault(account, act, self.p.chain_id, nonce, fee, to, sum),
        };
        t.add_signature(w.keypair());
        self.multi_step(n, t, Self::vault_need(v))
    }

    /// Подписать и отправить операцию; в сети с лёгкими блоками — дождаться записи. `explain` — понятная
    /// причина отказа. Возвращает операцию и заплаченную комиссию.
    fn send_op(&self, n: &mut NodeClient, nonce: u64, op: nxc_chain::NodeOp, explain: impl Fn(&str) -> Option<Reply>) -> Result<(nxc_chain::NodeTx, u64), Reply> {
        use nxc_chain::NodeOp;
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        let w = self.wallet()?;
        let a = n.account(&w.public, 0).map_err(off)?;
        let make = |w: &Wallet, fee: u64| nxc_chain::NodeTx::signed(w.keypair(), self.p.chain_id, nonce, fee, op.clone());
        let size = nxc_consensus::fee::min_fee_for_size(&self.p, make(w, 0).size());
        let fee_for = |a: &nxc_wallet::AccountInfo| if a.light_fee > 0 { a.light_fee + size } else { a.fee.max(size) };
        let fee = fee_for(&a);
        // Сколько уйдёт с кошелька. Забирающий замок не платит: комиссия — из замка.
        let need = match &op {
            NodeOp::LockCreate { amount, .. } => amount.saturating_add(fee),
            NodeOp::LockClaim { .. } => 0,
            _ => fee,
        };
        if need > a.balance {
            return Err(Reply::err("not_enough_funds", &format!("нужно {} NXC вместе с комиссией {}, на кошельке {}", format_atoms(need), format_atoms(fee), format_atoms(a.balance))));
        }
        let t = make(w, fee);
        if let Err(why) = n.send(t.clone()).map_err(off)? {
            return Err(explain(&why).unwrap_or_else(|| Reply::err("rejected", &format!("узел не принял: {why}"))));
        }
        let paid = if self.p.light_blocks { self.deliver(t.clone().into(), &|w, f| make(w, f).into(), &fee_for)?.2 } else { fee };
        Ok((t, paid))
    }

    /// Розыгрыш к запуску (SPEC 3.9): замок на адрес, ключа от которого нет ни у кого; вместо хеша секрета —
    /// ключ основной сети. Забрать такой замок нельзя, монеты вернутся по сроку сами.
    fn raffle(&self, r: &Request) -> Result<Reply, Reply> {
        use nxc_consensus::params::{RAFFLE_MIN, RAFFLE_UNLOCK, RAFFLE_UNTIL, TESTNET};
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        if self.p.name == nxc_consensus::params::MAINNET.name {
            return Err(Reply::err("raffle_closed", "розыгрыш идёт в тестовой сети"));
        }
        let me = self.wallet()?.public;
        let mut n = self.node()?;
        let (_, locks) = n.locks(&me).map_err(off)?;
        let mine: Vec<_> = locks.into_iter().map(|(_, l)| l).filter(|l| l.owner == me && nxc_wallet::raffle::counts(l)).collect();
        let main = mine.first().map(|l| l.hash);
        if r.arg(0).is_none() {
            let main = main.map(|k| nxc_crypto::wallet_keys::address(&k).to_uppercase()).unwrap_or_default();
            return Ok(amount(Reply::ok(), "amount", mine.iter().map(|l| l.amount).sum()).str("main", &main));
        }
        if self.p.name == TESTNET.name && now_secs() >= RAFFLE_UNTIL {
            return Err(Reply::err("raffle_closed", "запись закончилась"));
        }
        let sum = parse_amount(r.need(0, "сумма")?).ok_or_else(|| Reply::err("bad_amount", "сумма непонятна (пример: 1.5)"))?;
        if sum < RAFFLE_MIN {
            return Err(Reply::err("raffle_small", &format!("записать можно от {} NXC", format_atoms(RAFFLE_MIN))));
        }
        // Добавка — всегда к своему сектору: второй адрес у того же кошелька только запутал бы.
        let hash = match main {
            Some(k) => k,
            None => parse_address(r.need(1, "адрес основной сети")?).filter(nxc_crypto::is_key).ok_or_else(|| Reply::err("bad_address", "адрес с ошибкой"))?,
        };
        let nonce = n.account(&me, 0).map_err(off)?.nonce;
        let op = nxc_chain::NodeOp::LockCreate { to: nxc_wallet::raffle::key(), amount: sum, hash, until: RAFFLE_UNLOCK };
        let (_, fee) = self.send_op(&mut n, nonce, op, |_| None)?;
        Ok(amount(Reply::ok(), "fee", fee))
    }

    /// Замок на монеты (SPEC 2.7).
    fn lock(&self, r: &Request) -> Result<Reply, Reply> {
        use nxc_chain::{NodeOp, Tx};
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        let old = |e: std::io::Error| if e.kind() == std::io::ErrorKind::Unsupported { Reply::err("node_old", "узел не умеет замки — его нужно обновить") } else { off(e) };
        let show = |k: &[u8; 32]| nxc_crypto::wallet_keys::address(k).to_uppercase();
        let hex32 = |i: usize, what: &str| n_offers_match(r.need(i, what)?).ok_or_else(|| Reply::err("bad_hex", &format!("{what} — 64 знака 0-9, a-f")));
        let w = self.wallet()?;
        let me = w.public;
        let mut n = self.node()?;
        let nonce = n.account(&me, 0).map_err(off)?.nonce;
        match r.cmd.as_str() {
            "locks" => {
                let (now, mut list) = n.locks(&me).map_err(old)?;
                list.sort_by_key(|(_, l)| l.until);
                let items: Vec<String> = list
                    .iter()
                    .map(|(id, l)| {
                        let mine = l.owner == me;
                        let mut x = amount(Reply::ok().str("id", &hex(id)).str("role", if mine { "owner" } else { "to" }), "amount", l.amount)
                            .str("peer", &show(if mine { &l.to } else { &l.owner }))
                            .str("hash", &hex(&l.hash))
                            .num("until", l.until)
                            .num("secs_left", l.until.saturating_sub(now.max(now_secs())))
                            .bool("expired", l.until <= now);
                        // Свой секрет хранить не нужно: он выводится из ключа и номера транзакции замка.
                        if mine && let Some(s) = (0..nonce).rev().find(|k| nxc_chain::tx::lock_id(&me, *k) == *id).map(|k| w.lock_secret(k, &l.to)).filter(|s| nxc_crypto::sha256(s) == l.hash) {
                            x = x.str("secret", &hex(&s));
                        }
                        x.object()
                    })
                    .collect();
                Ok(Reply::ok().num("now", now).raw("items", format!("[{}]", items.join(","))))
            }
            "lock_create" => {
                let to = parse_address(r.need(0, "адрес получателя")?).ok_or_else(|| Reply::err("bad_address", "адрес с ошибкой"))?;
                let sum = parse_amount(r.need(1, "сумма")?).ok_or_else(|| Reply::err("bad_amount", "сумма непонятна (пример: 1.5)"))?;
                let bad = || Reply::err("bad_term", "срок — часы или минуты: 24h, 90m");
                let term = r.need(2, "срок: 24h или 90m")?;
                let unit = if term.ends_with('h') { 3_600 } else if term.ends_with('m') { 60 } else { return Err(bad()) };
                let secs = term[..term.len() - 1].parse::<u64>().ok().and_then(|v| v.checked_mul(unit)).ok_or_else(bad)?;
                if to == me || !nxc_crypto::is_key(&to) {
                    return Err(Reply::err("bad_lock_to", "запереть можно только для другого человека: не для себя и не для сейфа"));
                }
                if sum < self.p.lock_min_amount {
                    return Err(Reply::err("lock_small", &format!("запереть можно от {} NXC", format_atoms(self.p.lock_min_amount))));
                }
                let (now, _) = n.locks(&me).map_err(old)?;
                let until = now.max(now_secs()) + secs;
                // Меньше двух запасов — получатель не успеет забрать; предел сеть считает по своему времени.
                if secs < 2 * self.p.lock_margin_secs || until > now + self.p.lock_max_secs {
                    return Err(Reply::err("bad_term", &format!("срок — от {} минут до {} дней", 2 * self.p.lock_margin_secs / 60, self.p.lock_max_secs / 86_400)));
                }
                let own = w.lock_secret(nonce, &to);
                let given = if r.arg(3).is_some() { Some(hex32(3, "хеш секрета")?) } else { None };
                let hash = given.unwrap_or_else(|| nxc_crypto::sha256(&own));
                let (t, fee) = self.send_op(&mut n, nonce, NodeOp::LockCreate { to, amount: sum, hash, until }, |_| None)?;
                let x = amount(Reply::ok().str("id", &hex(&t.lock_id())).str("hash", &hex(&hash)).num("until", until).bool("confirmed", self.p.light_blocks), "fee", fee);
                Ok(if given.is_none() { x.str("secret", &hex(&own)) } else { x })
            }
            "lock_claim" => {
                let (id, secret) = (hex32(0, "номер замка")?, hex32(1, "секрет")?);
                let (now, list) = n.locks(&id).map_err(old)?;
                let l = list.into_iter().find(|(i, _)| *i == id).map(|(_, l)| l).ok_or_else(|| Reply::err("no_lock", "такого замка нет: монеты уже забрали или они вернулись хозяину"))?;
                if l.to != me {
                    return Err(Reply::err("not_yours", "этот замок не для вашего кошелька"));
                }
                if nxc_crypto::sha256(&secret) != l.hash {
                    return Err(Reply::err("wrong_secret", "секрет не подходит к этому замку"));
                }
                if now >= l.until {
                    return Err(Reply::err("lock_expired", "срок вышел — монеты возвращаются хозяину"));
                }
                // Секрет станет виден всем раньше, чем блок с монетами: у самого срока его раскрывать опасно.
                if r.arg(2) != Some("now") && now.max(now_secs()) + self.p.lock_margin_secs > l.until {
                    return Err(Reply::err("too_late", "до срока слишком мало: секрет станет виден, а монеты могут не успеть прийти"));
                }
                let (_, fee) = self.send_op(&mut n, nonce, NodeOp::LockClaim { lock: id, owner: l.owner, secret }, |why| {
                    why.contains("LockExpired").then(|| Reply::err("lock_expired", "срок вышел — монеты возвращаются хозяину"))
                })?;
                Ok(amount(amount(Reply::ok().bool("confirmed", self.p.light_blocks), "amount", l.amount.saturating_sub(fee)), "fee", fee))
            }
            _ => {
                let id = hex32(0, "номер замка")?;
                let mut before = 0;
                loop {
                    let page = n.history(&self.p, &me, before, 200).map_err(off)?;
                    for (_, _, t) in &page {
                        if let Tx::Node(x) = t && let NodeOp::LockClaim { lock, secret, .. } = &x.op && *lock == id {
                            return Ok(Reply::ok().str("secret", &hex(secret)).str("by", &show(&x.from)));
                        }
                    }
                    match page.iter().map(|(h, ..)| *h).filter(|h| *h > 0).min() {
                        Some(h) if h != before => before = h,
                        _ => return Err(Reply::err("not_taken", "этот замок ещё никто не забирал")),
                    }
                }
            }
        }
    }

    /// Сейф с меняющимся составом (SPEC 2.6).
    fn vault(&self, r: &Request) -> Result<Reply, Reply> {
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        let old = |_| Reply::err("node_old", "узел не умеет такие сейфы — его нужно обновить");
        let w = self.wallet()?;
        if r.cmd == "vault_create" {
            let bad = || Reply::err("bad_rule", &format!("подписей — число (не больше {} и не больше, чем людей) или доля вроде 1/2; людей — до {}, 0 — без ограничения", self.p.vault_max_sigs, self.p.vault_max_members));
            let (a, b) = r.need(0, "сколько подписей: 4 или 1/2")?.split_once('/').unwrap_or((r.need(0, "")?, "0"));
            let rule = (a.parse::<u8>().map_err(|_| bad())?, b.parse::<u8>().map_err(|_| bad())?);
            let max: u16 = r.need(1, "сколько людей, 0 — без ограничения")?.parse().map_err(|_| bad())?;
            let name = r.rest(2);
            if name.len() as u64 > self.p.vault_name_bytes {
                return Err(Reply::err("too_long", "название длиннее 30 букв"));
            }
            let mut n = self.node()?;
            let nonce = n.account(&w.public, 0).map_err(off)?.nonce;
            let op = NodeOp::VaultCreate { rule, max, name: name.into_bytes() };
            let (t, fee) = self.send_op(&mut n, nonce, op, |why| why.contains("BadVault").then(bad))?;
            let account = t.vault_address();
            return Ok(amount(Reply::ok().str("address", &nxc_crypto::wallet_keys::address(&account).to_uppercase()), "fee", fee));
        }
        let account = parse_address(r.need(0, "адрес сейфа")?).ok_or_else(|| Reply::err("bad_address", "адрес с ошибкой"))?;
        let mut n = self.node()?;
        let (list, joins) = n.vaults(&account).map_err(old)?;
        let v = list.into_iter().find(|(a, _)| *a == account).map(|(_, v)| v).ok_or_else(|| Reply::err("no_vault", "такого сейфа нет или к нему нельзя присоединиться"))?;
        let who = |i: usize| parse_address(r.need(i, "адрес человека")?).ok_or_else(|| Reply::err("bad_address", "адрес с ошибкой"));
        match r.cmd.as_str() {
            "vault_info" => Ok(Self::vault_reply(&account, &v).bool("member", v.has(&w.public))),
            "vault_join" => {
                if v.has(&w.public) {
                    return Err(Reply::err("already_member", "вы уже участник этого сейфа"));
                }
                let limit = if v.max == 0 { self.p.vault_max_members } else { v.max.into() };
                if v.members.len() as u64 >= limit {
                    return Err(Reply::err("vault_full", "в сейфе уже максимум людей"));
                }
                let name = r.rest(1);
                if name.len() as u64 > self.p.vault_name_bytes {
                    return Err(Reply::err("too_long", "имя длиннее 30 букв"));
                }
                let consent = nxc_chain::tx::sign_consent(w.keypair(), self.p.chain_id, &account);
                n.join_put(&nxc_p2p::join::Join::new(w.keypair(), account, now_secs(), consent, name)).map_err(off)?;
                if !n.vaults(&w.public).map_err(off)?.1.iter().any(|j| j.vault == account && j.key == w.public) {
                    return Err(Reply::err("not_stored", "узел не принял заявку: в этот сейф уже слишком много заявок"));
                }
                Ok(Reply::ok())
            }
            "vault_accept" => {
                let key = who(1)?;
                // Свою копию заявок узел отдаёт участнику по его ключу.
                let joins = if joins.is_empty() { n.vaults(&w.public).map_err(off)?.1 } else { joins };
                let j = joins.into_iter().find(|j| j.vault == account && j.key == key).ok_or_else(|| Reply::err("bad_request", "такой заявки уже нет"))?;
                self.vault_act(n, account, &v, nxc_chain::VaultAct::Add(j.consent), key, 0)
            }
            _ => self.vault_act(n, account, &v, nxc_chain::VaultAct::Remove, who(1)?, 0),
        }
    }

    /// Положить подписанный запрос на узел; подписей хватило — отправить перевод и довести до блока.
    fn multi_step(&self, mut n: NodeClient, mut t: nxc_chain::Transfer, need: u64) -> Result<Reply, Reply> {
        let off = |e: std::io::Error| Reply::err("node_offline", &e.to_string());
        let signers = t.signers();
        let have = signers.len() as u64;
        let r = amount(amount(Reply::ok().str("id", &hex(&t.request_id())), "amount", t.amount), "fee", t.fee).num("signed", have).num("need", need);
        n.request_put(&t).map_err(off)?;
        if have < need {
            let stored = n.requests(&self.p, &t.from).map_err(|_| Reply::err("node_old", "узел не умеет счета с несколькими подписями — его нужно обновить"))?;
            // Чужие подписи узел мог получить раньше нас — важно, что наша дошла.
            let ours = stored.iter().any(|(_, x)| x.request_id() == t.request_id() && {
                let there = x.signers();
                signers.iter().all(|k| there.contains(k)) || there.len() as u64 >= need
            });
            if !ours {
                return Err(Reply::err("not_stored", &format!("узел не принял запрос: у одного участника не больше {} открытых запросов на счёт", self.p.multi_per_signer)));
            }
            return Ok(r.bool("sent", false));
        }
        t.trim(need as usize);
        let (from, nonce) = (t.from, t.nonce);
        if let Err(why) = n.send(t.clone()).map_err(off)?
            // Второй раз нажали «дослать» — перевод уже в очереди, это не ошибка.
            && n.account(&from, 0).map_err(off)?.nonce <= nonce
        {
            return Err(Reply::err("rejected", &format!("узел не принял перевод: {why}")));
        }
        if !self.p.light_blocks {
            return Ok(r.bool("sent", true));
        }
        let tx: nxc_chain::Tx = t.into();
        let (how, secs, _) = self.deliver(tx.clone(), &|_, _| tx.clone(), &|_| 0)?;
        Ok(r.bool("sent", true).str("how", how).num("seconds", secs))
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

impl App {
    pub fn new(p: Params, file: String, node: Option<String>, socks: Option<String>, list: std::path::PathBuf) -> Self {
        Self { p, file, node, socks, wallet: None, list, sync: None, received: Vec::new(), chat: None, chats: std::collections::HashMap::new(), presence: None, last_maturing: None, first_password: None, second_password: None }
    }
}

pub fn run(p: Params, file: String, node: Option<String>, socks: Option<String>, list: Option<String>) {
    let list = list.map_or_else(|| std::path::Path::new(&file).with_file_name("wallets.txt"), std::path::PathBuf::from);
    let mut app = App::new(p, file, node, socks, list);
    let stdin = std::io::stdin();
    serve("nxc-wallet", COMMANDS, stdin.lock(), std::io::stdout(), |r| Some(app.handle(r).unwrap_or_else(|e| e)));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// J-156: у основного кошелька для подарка свои слова и файл; неиспользованный кошелёк удаляется, файл остаётся рядом.
    #[test]
    fn gift_wallet_is_new_and_unused_wallet_is_deleted() {
        let dir = std::env::temp_dir().join(format!("nxc-del-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, list) = (dir.join("a.nxcw"), dir.join("wallets.txt"));
        // До запуска сети узел не нужен. Дата своя: в сборке дня запуска основная сеть уже идёт.
        let mut a = App::new(nxc_consensus::Params { genesis_time: u64::MAX, ..nxc_consensus::params::MAINNET.clone() }, file.display().to_string(), None, None, list.clone());
        let mut run = |l: &str| a.handle(&Request::parse(l).unwrap()).unwrap_or_else(|e| e).line(None);
        assert!(run("wallet_delete").contains("locked"));
        let words = run("create password-1");
        let gift = run("gift_new 12 password-2");
        let get = |s: &str, k: &str| s.split(&format!("\"{k}\":\"")).nth(1).unwrap().split('"').next().unwrap().to_string();
        assert!(get(&words, "words") != get(&gift, "words") && get(&words, "address") != get(&gift, "address"));
        let (_, main) = nxc_wallet::gift::check(&get(&gift, "claim")).unwrap();
        assert_eq!(nxc_crypto::wallet_keys::address(&main).to_uppercase(), get(&gift, "address"));
        let hex = get(&gift, "file");
        let sealed: Vec<u8> = (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
        assert_eq!(keystore::decrypt(&sealed, "password-2").unwrap(), get(&gift, "words"));
        run("wallet_add Лишний");
        assert!(run("wallet_delete").contains("\"ok\":true"));
        assert!(!file.exists() && nxc_wallet::registry::load(&list).is_empty() && run("address").contains("locked"));
        assert!(std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("a.nxcw.deleted-")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
