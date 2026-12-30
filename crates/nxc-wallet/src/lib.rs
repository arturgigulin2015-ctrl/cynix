//! Ядро кошелька Cynix (SPEC 1, 10; J-043). Приложение и командная строка только вызывают его.
//!
//! - `Wallet`: слова BIP39 → ключ SLIP-0010 по пути `m/44'/coin_type'/account'/0'/index'` → адрес.
//!   Ключ живёт только в памяти кошелька, наружу уходят адрес и подписанные переводы.
//! - `NodeClient`: связь с узлом по TCP (или через Tor): баланс, nonce, подсказка комиссии,
//!   отправка перевода с ответом «принят» / причина отказа.

pub mod app_mode;
pub mod keystore;
pub mod gift;
pub mod multi;
pub mod raffle;
pub mod registry;
pub mod sync;
pub mod sys;
pub mod chat;

use std::io::BufReader;
use std::net::TcpStream;
use std::time::Duration;

use nxc_chain::{NodeOp, NodeTx, Transfer, Tx};
use nxc_consensus::fee::min_fee_for_size;
use nxc_consensus::Params;
use nxc_crypto::wallet_keys::{MnemonicError, address, mnemonic_to_seed, slip10_ed25519};
use nxc_crypto::{Keypair, PublicKey};
use nxc_p2p::proto::{Msg, socks5_connect};

pub struct Wallet {
    key: Keypair,
    /// Секрет ключа — только для того, чтобы свой узел отвечал на проверки (J-120).
    secret: [u8; 32],
    pub public: PublicKey,
    pub address: String,
}

/// Пароль с клавиатуры. С флагом `--show-passwords` (J-112) он виден при вводе — чтобы проверить,
/// что набрали; без флага ввод скрыт.
pub fn prompt_secret(prompt: &str) -> std::io::Result<String> {
    if std::env::args().any(|a| a == "--show-passwords") {
        use std::io::Write;
        print!("{prompt}");
        std::io::stdout().flush()?;
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        return Ok(line.trim_end_matches(['\n', '\r']).to_string());
    }
    rpassword::prompt_password(prompt)
}

/// Слова из файла кошелька: зашифрованный — пароль из `NXC_WALLET_PASSWORD` или с клавиатуры;
/// старый открытый файл читается как есть (только тестовые сети — проверяет вызывающий).
/// Возвращает (слова, был ли файл зашифрован).
pub fn read_words(path: &str) -> Result<(String, bool), String> {
    let data = std::fs::read(path).map_err(|e| format!("не прочитать {path}: {e}"))?;
    if !keystore::is_encrypted(&data) {
        return Ok((String::from_utf8_lossy(&data).trim().to_string(), false));
    }
    let ask = |env: &str, q: String| match std::env::var(env) {
        Ok(p) => Ok(p),
        Err(_) => prompt_secret(&q).map_err(|e| format!("не прочитать пароль: {e}")),
    };
    let password = ask("NXC_WALLET_PASSWORD", format!("Пароль кошелька {path}: "))?;
    let words = if keystore::needs_two(&data) {
        let second = ask("NXC_WALLET_PASSWORD2", "Второй пароль: ".into())?;
        keystore::decrypt_two(&data, &password, &second)
    } else {
        keystore::decrypt(&data, &password)
    };
    words.map(|w| (w, true)).map_err(|_| "неверный пароль или файл испорчен".into())
}

/// Найти работу лёгкого блока (BLAKE3 заголовка ≤ target лёгкой сложности) на всех ядрах.
/// `stop` — прервать.
pub fn mine_light(p: &Params, b: nxc_chain::Block, stop: impl Fn() -> bool + Sync) -> Option<nxc_chain::Block> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let target = nxc_consensus::chainwork::target_from_difficulty(p.light_difficulty);
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get) as u64;
    let done = AtomicBool::new(false);
    let found = std::sync::Mutex::new(None);
    if sys::is_web() {
        // Страница работает в одном потоке.
        let mut h = b.header;
        loop {
            for _ in 0..50_000 {
                if h.hash() <= target {
                    return Some(nxc_chain::Block { header: h, txs: b.txs });
                }
                h.nonce = h.nonce.wrapping_add(1);
            }
            if stop() {
                return None;
            }
        }
    }
    std::thread::scope(|s| {
        for t in 0..threads {
            let (mut h, done, found, stop) = (b.header, &done, &found, &stop);
            h.nonce = t;
            s.spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    for _ in 0..50_000 {
                        if h.hash() <= target {
                            *found.lock().expect("находка") = Some(h);
                            done.store(true, Ordering::Relaxed);
                            return;
                        }
                        h.nonce = h.nonce.wrapping_add(threads);
                    }
                    if stop() {
                        done.store(true, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    let h = found.into_inner().expect("находка")?;
    Some(nxc_chain::Block { header: h, txs: b.txs })
}

impl Wallet {
    /// Кошелёк из слов (и необязательного пароля к словам), счёт `account`, адрес номер `index`.
    pub fn from_words(p: &Params, words: &str, passphrase: &str, account: u32, index: u32) -> Result<Self, MnemonicError> {
        let seed = mnemonic_to_seed(words, passphrase)?;
        let (secret, _) = slip10_ed25519(&seed, &[44, p.wallet_coin_type, account, 0, index]);
        let key = Keypair::from_secret(&secret);
        let public = key.public();
        Ok(Self { key, secret, public, address: address(&public) })
    }

    /// Ключ (для узла: его ключ `node_key` — это кошелёк из своих слов).
    /// Секрет ключа шестнадцатерично — передать своему узлу (`node_key`), чтобы он отвечал на
    /// проверки от имени этого кошелька (J-120). Не показывать человеку.
    pub fn secret_hex(&self) -> String {
        self.secret.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Секрет своего замка (SPEC 2.7): выводится из ключа кошелька, поэтому не теряется вместе с программой.
    pub fn lock_secret(&self, nonce: u64, to: &PublicKey) -> [u8; 32] {
        nxc_crypto::hash_parts(&[b"cynix-lock-secret", &self.secret, &nonce.to_le_bytes(), to])
    }

    pub const fn keypair(&self) -> &Keypair {
        &self.key
    }

    /// Подписанная транзакция узла (регистрация, выход). Комиссия — минимальная за размер.
    pub fn node_tx(&self, p: &Params, op: NodeOp, nonce: u64) -> NodeTx {
        let size = NodeTx::signed(&self.key, p.chain_id, nonce, 0, op.clone()).size();
        NodeTx::signed(&self.key, p.chain_id, nonce, min_fee_for_size(p, size), op)
    }

    /// Подписанный перевод.
    pub fn transfer(&self, p: &Params, to: PublicKey, amount: u64, fee: u64, nonce: u64) -> Transfer {
        self.transfer_memo(p, to, amount, fee, nonce, vec![])
    }

    /// Перевод с подписью-запиской (memo) — например, адрес Ethereum для моста.
    pub fn transfer_memo(&self, p: &Params, to: PublicKey, amount: u64, fee: u64, nonce: u64, memo: Vec<u8>) -> Transfer {
        Transfer::signed(&self.key, p.chain_id, nonce, fee, to, amount, memo)
    }
}

/// Что узел знает о счёте.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountInfo {
    pub balance: u64,
    /// Номер следующего перевода (с учётом ещё не попавших в блок).
    pub nonce: u64,
    /// Комиссия, с которой перевод попадёт в ближайшие блоки.
    pub fee: u64,
    pub height: u64,
    /// Награды майнера, которые ещё созревают (SPEC 3.5, `coinbase_maturity`).
    pub maturing: u64,
    /// Высота, на которой созреет ближайшая награда; 0 — созревающих нет.
    pub unlock: u64,
    /// Комиссия быстрого перевода (лёгкий блок); 0 — в этой сети лёгких блоков нет.
    pub light_fee: u64,
    /// Сколько транзакций счёта уже записано в блоки (следующая неподтверждённая — с этим nonce).
    pub confirmed: u64,
}

/// Время цепи и замки: (номер, запись).
pub type ChainLocks = (u64, Vec<([u8; 32], nxc_state::Lock)>);

/// Сейфы по адресам и заявки на вход.
pub type VaultsAndJoins = (Vec<(PublicKey, nxc_state::Vault)>, Vec<nxc_p2p::join::Join>);

pub struct NodeClient {
    link: sys::Link,
    max_frame: u32,
}

impl NodeClient {
    /// `socks` — адрес Tor (127.0.0.1:9050), если узел — `.onion` или нужна анонимность.
    pub fn connect(p: &Params, node: &str, socks: Option<&str>) -> std::io::Result<Self> {
        let max_frame = p.max_block_bytes as u32 + 1_024;
        if sys::is_web() {
            return Ok(Self { link: sys::Link::web(), max_frame });
        }
        let s = match socks {
            Some(proxy) => {
                let (host, port) = node.rsplit_once(':').ok_or_else(|| std::io::Error::other("адрес без порта"))?;
                socks5_connect(proxy, host, port.parse().map_err(|_| std::io::Error::other("плохой порт"))?)?
            }
            None => TcpStream::connect(node)?,
        };
        s.set_read_timeout(Some(Duration::from_secs(30)))?;
        Ok(Self { link: sys::Link::Tcp(BufReader::new(s)), max_frame })
    }

    /// Ждать ответа нужного вида; остальные сообщения узла (приветствие, блоки) пропускаем.
    fn ask<T>(&mut self, m: &Msg, pick: impl Fn(Msg) -> Option<T>) -> std::io::Result<T> {
        m.write(&mut self.link)?;
        loop {
            let got = Msg::read(&mut self.link, self.max_frame)?;
            // Узел старше кошелька (J-136): ответа не будет.
            if matches!(got, Msg::Unsupported(_)) {
                return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "узел старой версии не знает этой команды"));
            }
            if let Some(x) = pick(got) {
                return Ok(x);
            }
        }
    }

    /// Положить зашифрованную записку в ящик синхронизации на узле (J-079).
    pub fn sync_put(&mut self, mailbox: [u8; 32], data: Vec<u8>) -> std::io::Result<()> {
        Msg::SyncPut { mailbox, data }.write(&mut self.link)
    }

    /// Записки ящика и наш адрес, каким его видит узел.
    pub fn sync_get(&mut self, mailbox: [u8; 32]) -> std::io::Result<(String, Vec<Vec<u8>>)> {
        self.ask(&Msg::SyncGet { mailbox }, |m| match m {
            Msg::SyncBox { you, items } => Some((you, items)),
            _ => None,
        })
    }

    /// Положить записки чата сделки на узел (J-127); принял ли он их — видно по `chat_get`.
    pub fn chat_put(&mut self, notes: &[nxc_p2p::chat::Note]) -> std::io::Result<()> {
        Msg::ChatPut(notes.iter().map(nxc_p2p::chat::Note::encode).collect()).write(&mut self.link)
    }

    /// Все записки сделки, которые есть у узла.
    pub fn chat_get(&mut self, offer: [u8; 32]) -> std::io::Result<Vec<Vec<u8>>> {
        self.ask(&Msg::ChatGet { offer }, |m| match m {
            Msg::Chat(items) => Some(items),
            _ => None,
        })
    }

    /// Положить на узел запрос на подпись (SPEC 2.5); принял ли — видно по `requests`.
    pub fn request_put(&mut self, t: &Transfer) -> std::io::Result<()> {
        let now = sys::now_secs();
        Msg::MultiPut(vec![[&now.to_le_bytes()[..], &t.encode()].concat()]).write(&mut self.link)
    }

    /// Запросы на подпись счетов, где участвует ключ: (когда замечен, перевод с подписями).
    pub fn requests(&mut self, p: &Params, key: &PublicKey) -> std::io::Result<Vec<(u64, Transfer)>> {
        let items = self.ask(&Msg::MultiGet { key: *key }, |m| match m {
            Msg::MultiList(v) => Some(v),
            _ => None,
        })?;
        Ok(items
            .iter()
            .filter_map(|b| {
                let (seen, tx) = b.split_first_chunk::<8>()?;
                match Tx::decode(tx, p.max_memo_bytes as usize).ok()? {
                    // Узлу не верим: подписи проверяем сами.
                    Tx::Transfer(t) if t.request_ok() => Some((u64::from_le_bytes(*seen), t)),
                    _ => None,
                }
            })
            .collect())
    }

    /// Сейфы ключа (или сейф с этим адресом) и заявки на вход (SPEC 2.6).
    pub fn vaults(&mut self, key: &PublicKey) -> std::io::Result<VaultsAndJoins> {
        let items = self.ask(&Msg::VaultGet { key: *key }, |m| match m {
            Msg::Vaults(v) => Some(v),
            _ => None,
        })?;
        let (mut vaults, mut joins) = (Vec::new(), Vec::new());
        for b in &items {
            match b.split_first() {
                Some((0, r)) => vaults.extend(r.split_first_chunk::<32>().and_then(|(a, r)| Some((*a, nxc_state::Vault::from_bytes(r)?)))),
                Some((1, r)) => joins.extend(nxc_p2p::join::Join::decode(r).filter(nxc_p2p::join::Join::signature_ok)),
                _ => {}
            }
        }
        Ok((vaults, joins))
    }

    /// Сколько монет в сети: высота, выпущено минус сожжено, сожжено (J-143).
    pub fn supply(&mut self) -> std::io::Result<(u64, u64, u64)> {
        self.ask(&Msg::GetSupply, |m| match m {
            Msg::Supply { height, circulating, burned } => Some((height, circulating, burned)),
            _ => None,
        })
    }

    /// Время цепи и замки ключа (или замок с этим номером) — SPEC 2.7.
    pub fn locks(&mut self, key: &[u8; 32]) -> std::io::Result<ChainLocks> {
        let items = self.ask(&Msg::LockGet { key: *key }, |m| match m {
            Msg::Locks(v) => Some(v),
            _ => None,
        })?;
        let (mut now, mut locks) = (0, Vec::new());
        for b in &items {
            match b.split_first() {
                Some((0, r)) => now = r.try_into().map_or(0, u64::from_le_bytes),
                Some((1, r)) => locks.extend(r.split_first_chunk::<32>().and_then(|(id, r)| Some((*id, nxc_state::Lock::from_bytes(r)?)))),
                _ => {}
            }
        }
        Ok((now, locks))
    }

    pub fn join_put(&mut self, j: &nxc_p2p::join::Join) -> std::io::Result<()> {
        Msg::JoinPut(vec![j.encode()]).write(&mut self.link)
    }

    /// Все предложения и сделки рынка (SPEC 4.5): (номер, предложение).
    pub fn offers(&mut self) -> std::io::Result<Vec<([u8; 32], nxc_state::Offer)>> {
        let items = self.ask(&Msg::GetOffers, |m| match m {
            Msg::Offers(v) => Some(v),
            _ => None,
        })?;
        Ok(items
            .iter()
            .filter_map(|b| Some((b.get(..32)?.try_into().ok()?, nxc_state::Offer::from_bytes(&b[32..])?)))
            .collect())
    }

    pub fn account(&mut self, key: &PublicKey, amount: u64) -> std::io::Result<AccountInfo> {
        self.ask(&Msg::GetAccount { key: *key, amount }, |m| match m {
            Msg::Account { balance, nonce, fee, height, maturing, unlock, light_fee, confirmed } => Some(AccountInfo { balance, nonce, fee, height, maturing, unlock, light_fee, confirmed }),
            _ => None,
        })
    }

    /// Заготовка лёгкого блока (SPEC 3.7, проект): `None` — переводов для лёгкого блока у узла нет.
    pub fn light_template(&mut self, p: &Params) -> std::io::Result<Option<nxc_chain::Block>> {
        let bytes = self.ask(&Msg::GetTemplate { miner: [0; 32], algo: nxc_chain::LIGHT_ALGO }, |m| match m {
            Msg::Template { block, .. } => Some(block),
            _ => None,
        })?;
        if bytes.is_empty() {
            return Ok(None);
        }
        nxc_chain::Block::decode(&bytes, p.max_block_bytes as usize, p.max_memo_bytes as usize).map(Some).map_err(|e| std::io::Error::other(format!("плохая заготовка: {e:?}")))
    }

    /// Обычная заготовка блока на вершине (для спам-теста: из неё строится пустой лёгкий блок).
    pub fn normal_template(&mut self, p: &Params) -> std::io::Result<nxc_chain::Block> {
        let bytes = self.ask(&Msg::GetTemplate { miner: [0; 32], algo: 255 }, |m| match m {
            Msg::Template { block, .. } => Some(block),
            _ => None,
        })?;
        nxc_chain::Block::decode(&bytes, p.max_block_bytes as usize, p.max_memo_bytes as usize).map_err(|e| std::io::Error::other(format!("плохая заготовка: {e:?}")))
    }

    /// Блоки основной цепи с высоты `from`, не больше `count` (вызывающий знает, что они есть).
    /// Начальный блок и блоки без тела (старше окна хранения) узел не отдаёт — тогда ошибка через 20 с.
    /// Блок другой высоты, разосланный узлом в это же время, пропускается.
    pub fn blocks(&mut self, p: &Params, from: u64, count: u64) -> std::io::Result<Vec<nxc_chain::Block>> {
        let count = count.min(p.sync_range_blocks);
        Msg::GetBlocks { from, count: count as u32 }.write(&mut self.link)?;
        let mut out: Vec<nxc_chain::Block> = Vec::new();
        // Своё время ожидания: новые блоки сети приходят в то же соединение и сбрасывали бы обычное.
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while (out.len() as u64) < count {
            if std::time::Instant::now() > end {
                return Err(std::io::Error::other(format!("не отдаёт блок {} — он не хранит полную историю?", from + out.len() as u64)));
            }
            let Msg::Block(b) = Msg::read(&mut self.link, self.max_frame)? else { continue };
            let b = nxc_chain::Block::decode(&b, p.max_block_bytes as usize, p.max_memo_bytes as usize).map_err(|e| std::io::Error::other(format!("плохой блок: {e:?}")))?;
            if b.header.height == from + out.len() as u64 && out.last().is_none_or(|l| l.header.hash() == b.header.prev_hash) {
                out.push(b);
            }
        }
        Ok(out)
    }

    /// Отправить блок узлу (ответа нет — узел проверит и разошлёт).
    pub fn submit_block(&mut self, b: &nxc_chain::Block) -> std::io::Result<()> {
        Msg::Block(b.encode()).write(&mut self.link)
    }

    /// История счёта (J-093): `(высота, метка блока, транзакция)` от новых к старым; высота 0 — ждёт блока.
    /// `before` — листать ниже этой высоты (0 — с вершины и мемпула).
    pub fn history(&mut self, p: &Params, key: &PublicKey, before: u64, limit: u16) -> std::io::Result<Vec<(u64, u64, Tx)>> {
        let items = self.ask(&Msg::GetHistory { key: *key, before, limit }, |m| match m {
            Msg::History(v) => Some(v),
            _ => None,
        })?;
        Ok(items
            .iter()
            .filter_map(|b| {
                let h = u64::from_le_bytes(b.get(..8)?.try_into().ok()?);
                let ts = u64::from_le_bytes(b.get(8..16)?.try_into().ok()?);
                Some((h, ts, Tx::decode(b.get(16..)?, p.max_memo_bytes as usize).ok()?))
            })
            .collect())
    }

    /// Отправить перевод. `Ok(Err(причина))` — узел отказал (мало денег, низкая комиссия…).
    pub fn send(&mut self, t: impl Into<Tx>) -> std::io::Result<Result<(), String>> {
        self.ask(&Msg::Tx(t.into().encode()), |m| match m {
            Msg::TxReply(r) => Some(if r.is_empty() { Ok(()) } else { Err(r) }),
            _ => None,
        })
    }
}

/// Запись истории для человека (J-093): что это, сколько, комиссия, с кем.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// `in`, `out`, `self`, `reward`, `node_register`, `node_register_free`, `node_exit`, `node_proof`,
    /// `offer_open`, `offer_cancel`, `offer_take`, `deal_done`,
    /// `vault_create`, `vault_add`, `vault_remove`, `lock_out`, `lock_in`, `lock_claim`, `lock_taken`.
    pub kind: &'static str,
    pub amount: u64,
    pub fee: u64,
    pub peer: Option<PublicKey>,
}

/// Разобрать транзакцию с точки зрения счёта `me`.
pub fn history_entry(me: &PublicKey, t: &Tx) -> HistoryEntry {
    let e = |kind, amount, fee, peer| HistoryEntry { kind, amount, fee, peer };
    match t {
        Tx::Coinbase { amount, .. } => e("reward", *amount, 0, None),
        // Состав сейфа (SPEC 2.6): для сейфа — кто вошёл или вышел, для человека — в какой сейф.
        Tx::Transfer(x) if x.as_vault().is_some_and(|v| v.act != nxc_chain::VaultAct::Pay) => {
            let kind = if matches!(x.as_vault().map(|v| &v.act), Some(nxc_chain::VaultAct::Add(_))) { "vault_add" } else { "vault_remove" };
            if &x.from == me { e(kind, 0, x.fee, Some(x.to)) } else { e(kind, 0, 0, Some(x.from)) }
        }
        Tx::Transfer(x) if &x.from == me && &x.to == me => e("self", x.amount, x.fee, None),
        Tx::Transfer(x) if &x.from == me => e("out", x.amount, x.fee, Some(x.to)),
        Tx::Transfer(x) => e("in", x.amount, 0, Some(x.from)),
        Tx::Node(n) => match &n.op {
            NodeOp::Register { .. } => e("node_register", 0, n.fee, None),
            NodeOp::RegisterFree { .. } => e("node_register_free", 0, n.fee, None),
            NodeOp::Exit { .. } => e("node_exit", 0, n.fee, None),
            NodeOp::Proof { .. } => e("node_proof", 0, n.fee, None),
            NodeOp::OfferOpen { amount, .. } => e("offer_open", *amount, n.fee, None),
            NodeOp::OfferCancel { .. } => e("offer_cancel", 0, n.fee, None),
            NodeOp::OfferTake { .. } => e("offer_take", 0, n.fee, None),
            NodeOp::DealDone { pay, .. } => e("deal_done", *pay, n.fee, None),
            // Замок (SPEC 2.7): запер, для меня заперли, я забрал, у меня забрали. Возврат по сроку — без транзакции.
            NodeOp::LockCreate { to, amount, .. } if &n.from == me => e("lock_out", *amount, n.fee, Some(*to)),
            NodeOp::LockCreate { amount, .. } => e("lock_in", *amount, 0, Some(n.from)),
            NodeOp::LockClaim { owner, .. } if &n.from == me => e("lock_claim", 0, n.fee, Some(*owner)),
            NodeOp::LockClaim { .. } => e("lock_taken", 0, 0, Some(n.from)),
            NodeOp::VaultCreate { .. } => e("vault_create", 0, n.fee, Some(n.vault_address())),
        },
    }
}

/// Строка истории для показа: запись и где она в цепи. `count` > 1 — несколько наград
/// подряд, свёрнутых в одну (J-094): `amount` — их сумма, высоты от `from_height` до `height`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    pub height: u64,
    pub from_height: u64,
    pub time: u64,
    pub tx: nxc_crypto::Hash,
    pub entry: HistoryEntry,
    pub maturing: bool,
    pub count: u64,
}

/// Свернуть подряд идущие награды за блоки в строки — у майнера сотни наград иначе закрывают
/// все переводы. В одной серии наград (без переводов между ними) созревающие и созревшие
/// сворачиваются каждые в свою строку: у майнера они идут вперемешку — на каждом блоке одна
/// награда начинает созревать, а другая созревает (J-099). Переводы порядок не меняют.
pub fn group_rewards(rows: Vec<HistoryRow>) -> Vec<HistoryRow> {
    let mut out: Vec<HistoryRow> = Vec::with_capacity(rows.len());
    let mut run = 0; // начало текущей серии наград в `out`
    for r in rows {
        if r.entry.kind != "reward" {
            out.push(r);
            run = out.len();
            continue;
        }
        if let Some(g) = out[run..].iter_mut().find(|g| g.maturing == r.maturing) {
            g.entry.amount += r.entry.amount;
            g.count += r.count;
            g.from_height = g.from_height.min(r.from_height);
            g.height = g.height.max(r.height);
            continue;
        }
        out.push(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_consensus::params::{MAINNET, TESTNET};

    const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn same_words_same_address_and_networks_differ() {
        let a = Wallet::from_words(&TESTNET, WORDS, "", 0, 0).unwrap();
        let b = Wallet::from_words(&TESTNET, WORDS, "", 0, 0).unwrap();
        assert_eq!(a.address, b.address);
        assert_eq!(a.address.len(), 60);
        assert_ne!(a.address, Wallet::from_words(&TESTNET, WORDS, "", 0, 1).unwrap().address, "другой индекс — другой адрес");
        assert_ne!(a.address, Wallet::from_words(&TESTNET, WORDS, "пароль", 0, 0).unwrap().address, "пароль к словам меняет ключ");
        assert_ne!(a.address, Wallet::from_words(&MAINNET, WORDS, "", 0, 0).unwrap().address, "тестовые монеты на другом адресе");
    }

    /// Слова тестового кошелька прежней testnet (J-054) дают ключ из параметров, и в genesis на нём монеты.
    #[test]
    fn testnet_faucet_words_match_genesis_funds() {
        let w = Wallet::from_words(&TESTNET, "praise slab banana soft join switch sentence price soap try ice will", "", 0, 0).unwrap();
        assert_eq!(w.public, nxc_consensus::params::TESTNET_FAUCET);
        let c = nxc_chain::Chain::new(nxc_consensus::params::TRIAL.clone(), 0);
        assert_eq!(c.state.account(&w.public).balance, 10_000 * nxc_consensus::amount::COIN);
        assert_eq!(c.state.globals.circulating, 10_000 * nxc_consensus::amount::COIN);
        assert!(nxc_consensus::params::MAINNET.genesis_funds.is_empty(), "в mainnet монет в genesis нет");
        assert!(TESTNET.genesis_funds.is_empty(), "и в testnet тоже (J-143)");
    }

    #[test]
    fn history_entry_sides() {
        let a = Wallet::from_words(&TESTNET, WORDS, "", 0, 0).unwrap();
        let t: Tx = a.transfer(&TESTNET, [5; 32], 100, 10, 0).into();
        assert_eq!(history_entry(&a.public, &t), HistoryEntry { kind: "out", amount: 100, fee: 10, peer: Some([5; 32]) });
        assert_eq!(history_entry(&[5; 32], &t), HistoryEntry { kind: "in", amount: 100, fee: 0, peer: Some(a.public) });
        let me: Tx = a.transfer(&TESTNET, a.public, 7, 10, 1).into();
        assert_eq!(history_entry(&a.public, &me).kind, "self");
        let cb = Tx::Coinbase { chain_id: 1, height: 3, to: a.public, amount: 60 };
        assert_eq!(history_entry(&a.public, &cb), HistoryEntry { kind: "reward", amount: 60, fee: 0, peer: None });
    }

    #[test]
    fn rewards_in_a_row_fold_into_one() {
        let row = |h: u64, kind: &'static str, amount: u64, maturing: bool| HistoryRow {
            height: h, from_height: h, time: h, tx: [0; 32], maturing, count: 1,
            entry: HistoryEntry { kind, amount, fee: 0, peer: None },
        };
        let g = group_rewards(vec![row(9, "reward", 5, true), row(8, "reward", 5, true), row(7, "reward", 5, false), row(6, "in", 3, false), row(5, "reward", 5, false), row(4, "reward", 5, false)]);
        let v: Vec<(&str, u64, u64, u64, u64)> = g.iter().map(|r| (r.entry.kind, r.entry.amount, r.count, r.height, r.from_height)).collect();
        assert_eq!(v, vec![("reward", 10, 2, 9, 8), ("reward", 5, 1, 7, 7), ("in", 3, 1, 6, 6), ("reward", 10, 2, 5, 4)]);
        // У майнера вперемешку: на каждом блоке одна созревает, другая созрела — две строки, а не сотня.
        let mixed: Vec<HistoryRow> = (0..6).map(|i| row(20 - i / 2, "reward", 5, i % 2 == 0)).collect();
        let g = group_rewards(mixed);
        let v: Vec<(bool, u64, u64, u64)> = g.iter().map(|r| (r.maturing, r.count, r.from_height, r.height)).collect();
        assert_eq!(v, vec![(true, 3, 18, 20), (false, 3, 18, 20)]);
    }

    #[test]
    fn transfer_is_signed_by_wallet_key() {
        let w = Wallet::from_words(&TESTNET, WORDS, "", 0, 0).unwrap();
        let t = w.transfer(&TESTNET, [5; 32], 100, 10, 0);
        assert_eq!(t.from, w.public);
        assert!(t.signature_ok());
    }
}
