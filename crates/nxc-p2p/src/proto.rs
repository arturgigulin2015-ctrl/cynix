//! Сообщения между узлами (J-034). Кадр: длина u32 | тип u8 | данные. Числа little-endian.
//! Кадр больше `max_frame` не читается — защита от «бесконечного» сообщения.
//! Синхронизация (J-038): `Locator` → `Hashes` → `GetBlocks` кусками у нескольких пиров.

use std::io::{self, Read, Write};

use nxc_crypto::Hash;

/// Версия общения узлов. Разные версии работают вместе (J-136, SPEC 7.5), поэтому:
/// - вид готового сообщения не менять — новое сообщение получает новый номер;
/// - в `Hello` можно только дописывать поля в конец: лишнее старый узел пропускает;
/// - незнакомое сообщение не рвёт связь: в ответ `Unsupported`.
///
/// 6 — обмен адресами пиров (J-116); 7 — новый ключ сообщений чата (J-125, J-126);
/// 8 — чат сделки отдельными сообщениями, хранится днями (J-127).
/// 9 — счета с несколькими подписями (SPEC 2.5, J-133).
/// 10 — сейфы с меняющимся составом и заявки на вход (SPEC 2.6, J-134).
/// 11 — замки на монеты (SPEC 2.7, J-137).
/// 12 — сколько монет выпущено (J-143).
pub const PROTOCOL: u32 = 12;
/// Самая старая версия, с которой ещё общаемся. Поднимать, только если иначе никак: все, кто старше,
/// останутся без сети.
pub const MIN_PROTOCOL: u32 = 10;
/// Последний номер сообщения, известный этой программе; больше — сообщение из будущего.
const LAST_KIND: u8 = 36;
/// Адресов в одном ответе `Addrs` не больше.
pub const MAX_ADDRS: usize = 200;
/// Хешей в локаторе не больше: 10 подряд + удвоение шага покрывают любую цепь.
pub const MAX_LOCATOR: usize = 64;
/// Записей истории счёта в одном ответе не больше (J-093): кошелёк листает страницами.
pub const MAX_HISTORY: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    /// `work` — вес цепи пира: синхронизируемся с самой тяжёлой, а не с самой длинной.
    Hello { chain_id: u32, protocol: u32, height: u64, tip: Hash, work: u128 },
    /// Пришли до `count` блоков основной цепи, начиная с высоты `from`.
    GetBlocks { from: u64, count: u32 },
    Block(Vec<u8>),
    Tx(Vec<u8>),
    Ping(u64),
    Pong(u64),
    /// Наши хеши основной цепи от вершины назад: 10 подряд, дальше шаг удваивается, последний — genesis.
    Locator(Vec<Hash>),
    /// Ответ на локатор: хеши основной цепи пира, начиная с высоты `start` (сразу после общего блока).
    Hashes { start: u64, hashes: Vec<Hash> },
    /// Кошелёк: счёт по ключу и подсказка комиссии для перевода суммы `amount` (J-043).
    GetAccount { key: Hash, amount: u64 },
    /// Ответ узла: баланс, следующий nonce (с учётом ждущих в мемпуле), комиссия, высота цепи.
    /// `maturing` — награды, которые ещё созревают; `unlock` — высота, на которой созреет ближайшая (0 — нет). J-057.
    /// `light_fee` — комиссия быстрого перевода (лёгкий блок, растущая доплата; 0 — нет лёгких блоков), J-066.
    /// `confirmed` — сколько транзакций счёта уже в блоках (nonce состояния; `nonce` — с учётом очереди), J-068.
    Account { balance: u64, nonce: u64, fee: u64, height: u64, maturing: u64, unlock: u64, light_fee: u64, confirmed: u64 },
    /// Ответ на `Tx`: пусто — принят в мемпул, иначе причина отказа.
    TxReply(String),
    /// Майнер: шаблон блока с наградой на ключ `miner` (J-046). `algo`: 0 RandomX, 1 KawPoW —
    /// чужой алгоритм узел даст только после запасного выхода (SPEC 3.2); 255 — по очереди.
    GetTemplate { miner: Hash, algo: u8 },
    /// Ответ узла: ключ RandomX для этой высоты и байты блока (найдя nonce, майнер шлёт `Block`).
    Template { seed: Hash, block: Vec<u8> },
    /// Синхронизация устройств (J-079): положить зашифрованное сообщение в ящик `mailbox`.
    SyncPut { mailbox: Hash, data: Vec<u8> },
    /// Забрать сообщения ящика; узел отвечает `SyncBox`.
    SyncGet { mailbox: Hash },
    /// `you` — адрес спросившего, каким его видит узел (так устройство узнаёт свой внешний IP).
    SyncBox { you: String, items: Vec<Vec<u8>> },
    /// Рынок (SPEC 4.5): все предложения и сделки; ответ — `Offers`, в каждом номер (32 байта) и байты предложения.
    GetOffers,
    Offers(Vec<Vec<u8>>),
    /// Кошелёк: история счёта `key` (J-093) — транзакции в блоках ниже `before` (0 — от вершины,
    /// тогда ещё и ждущие в мемпуле), не больше `limit` (и не больше `MAX_HISTORY`).
    GetHistory { key: Hash, before: u64, limit: u16 },
    /// Ответ: записи от новых к старым, каждая — высота (0 — ждёт блока) u64 | метка блока u64 | байты транзакции.
    History(Vec<Vec<u8>>),
    /// Узел (J-116): «я слушаю этот порт» — пир запоминает адрес «мой IP : порт». `id` — случайный
    /// номер узла: совпал со своим — это соединение с самим собой.
    Listen { port: u16, id: u64 },
    /// Пришли известные тебе адреса узлов; ответ — `Addrs` (не больше `MAX_ADDRS`).
    GetAddrs,
    Addrs(Vec<String>),
    /// Чат сделки (J-127): новые записки (`chat::Note`) — от кошелька узлу и между узлами.
    ChatPut(Vec<Vec<u8>>),
    /// Все записки сделки; ответ — `Chat`.
    ChatGet { offer: Hash },
    Chat(Vec<Vec<u8>>),
    /// Запросы на подпись (SPEC 2.5): каждый — когда впервые замечен (u64) и перевод с собранными подписями.
    MultiPut(Vec<Vec<u8>>),
    /// Запросы счетов, где есть этот ключ (или запросы счёта с этим адресом); ответ — `MultiList`.
    MultiGet { key: Hash },
    MultiList(Vec<Vec<u8>>),
    /// Заявки на вход в сейф (`join::Join`).
    JoinPut(Vec<Vec<u8>>),
    /// Сейфы, где есть этот ключ или куда он просится, либо сейф с этим адресом; ответ — `Vaults`.
    VaultGet { key: Hash },
    /// Куски: 0 ‖ адрес ‖ запись сейфа; 1 ‖ заявка.
    Vaults(Vec<Vec<u8>>),
    /// «Такого сообщения не знаю»: спросивший не ждёт ответа зря. На него не отвечают.
    Unsupported(u8),
    /// Замки, где ключ — хозяин или получатель, либо замок с этим номером; ответ — `Locks`.
    LockGet { key: Hash },
    /// Куски: 0 ‖ время цепи (u64); 1 ‖ номер ‖ запись замка.
    Locks(Vec<Vec<u8>>),
    /// Сколько монет в сети; ответ — `Supply`.
    GetSupply,
    /// `circulating` — выпущено минус сожжено, `burned` — сожжено всего, атомы.
    Supply { height: u64, circulating: u64, burned: u64 },
    /// Сообщение с номером новее `LAST_KIND`; содержимое отброшено.
    Unknown(u8),
}

/// Список кусков: длина u16 и байты.
fn join(items: &[Vec<u8>]) -> Vec<u8> {
    items.iter().flat_map(|x| [&(x.len() as u16).to_le_bytes()[..], x].concat()).collect()
}

fn split(b: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    let (mut items, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let n = usize::from(u16::from_le_bytes(b.get(i..i + 2).ok_or_else(|| bad("короткое сообщение"))?.try_into().expect("2 байта")));
        items.push(b.get(i + 2..i + 2 + n).ok_or_else(|| bad("короткое сообщение"))?.to_vec());
        i += 2 + n;
    }
    Ok(items)
}

fn hashes(b: &[u8]) -> Vec<Hash> {
    b.as_chunks::<32>().0.to_vec()
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

impl Msg {
    fn encode(&self) -> (u8, Vec<u8>) {
        match self {
            Self::Hello { chain_id, protocol, height, tip, work } => {
                let mut b = Vec::with_capacity(64);
                b.extend_from_slice(&chain_id.to_le_bytes());
                b.extend_from_slice(&protocol.to_le_bytes());
                b.extend_from_slice(&height.to_le_bytes());
                b.extend_from_slice(tip);
                b.extend_from_slice(&work.to_le_bytes());
                (0, b)
            }
            Self::GetBlocks { from, count } => {
                let mut b = from.to_le_bytes().to_vec();
                b.extend_from_slice(&count.to_le_bytes());
                (1, b)
            }
            Self::Block(x) => (2, x.clone()),
            Self::Tx(x) => (3, x.clone()),
            Self::Ping(n) => (4, n.to_le_bytes().to_vec()),
            Self::Pong(n) => (5, n.to_le_bytes().to_vec()),
            Self::Locator(h) => (6, h.concat()),
            Self::Hashes { start, hashes } => {
                let mut b = start.to_le_bytes().to_vec();
                b.extend_from_slice(&hashes.concat());
                (7, b)
            }
            Self::GetAccount { key, amount } => (8, [&key[..], &amount.to_le_bytes()].concat()),
            Self::Account { balance, nonce, fee, height, maturing, unlock, light_fee, confirmed } => {
                (9, [balance, nonce, fee, height, maturing, unlock, light_fee, confirmed].iter().flat_map(|v| v.to_le_bytes()).collect())
            }
            Self::TxReply(r) => (10, r.as_bytes().to_vec()),
            Self::GetTemplate { miner, algo } => (11, [&miner[..], &[*algo]].concat()),
            Self::Template { seed, block } => (12, [&seed[..], block].concat()),
            Self::SyncPut { mailbox, data } => (13, [&mailbox[..], data].concat()),
            Self::SyncGet { mailbox } => (14, mailbox.to_vec()),
            Self::GetOffers => (16, Vec::new()),
            Self::Offers(items) => {
                let mut b = Vec::new();
                for x in items {
                    b.extend_from_slice(&(x.len() as u16).to_le_bytes());
                    b.extend_from_slice(x);
                }
                (17, b)
            }
            Self::Listen { port, id } => (20, [&port.to_le_bytes()[..], &id.to_le_bytes()].concat()),
            Self::ChatPut(items) => (23, join(items)),
            Self::ChatGet { offer } => (24, offer.to_vec()),
            Self::Chat(items) => (25, join(items)),
            Self::MultiPut(items) => (26, join(items)),
            Self::MultiGet { key } => (27, key.to_vec()),
            Self::MultiList(items) => (28, join(items)),
            Self::JoinPut(items) => (29, join(items)),
            Self::VaultGet { key } => (30, key.to_vec()),
            Self::Vaults(items) => (31, join(items)),
            Self::Unsupported(kind) => (32, vec![*kind]),
            Self::LockGet { key } => (33, key.to_vec()),
            Self::Locks(items) => (34, join(items)),
            Self::GetSupply => (35, Vec::new()),
            Self::Supply { height, circulating, burned } => (36, [height.to_le_bytes(), circulating.to_le_bytes(), burned.to_le_bytes()].concat()),
            Self::Unknown(kind) => (*kind, Vec::new()),
            Self::GetAddrs => (21, Vec::new()),
            Self::Addrs(list) => {
                let mut b = Vec::new();
                for a in list.iter().take(MAX_ADDRS) {
                    let a = &a.as_bytes()[..a.len().min(255)];
                    b.push(a.len() as u8);
                    b.extend_from_slice(a);
                }
                (22, b)
            }
            Self::GetHistory { key, before, limit } => (18, [&key[..], &before.to_le_bytes(), &limit.to_le_bytes()].concat()),
            Self::History(items) => {
                let mut b = Vec::new();
                for x in items {
                    b.extend_from_slice(&(x.len() as u32).to_le_bytes());
                    b.extend_from_slice(x);
                }
                (19, b)
            }
            Self::SyncBox { you, items } => {
                let mut b = Vec::new();
                for x in std::iter::once(you.as_bytes()).chain(items.iter().map(Vec::as_slice)) {
                    b.extend_from_slice(&(x.len() as u16).to_le_bytes());
                    b.extend_from_slice(x);
                }
                (15, b)
            }
        }
    }

    fn decode(kind: u8, b: Vec<u8>) -> io::Result<Self> {
        let u64_at = |b: &[u8], i: usize| -> io::Result<u64> {
            b.get(i..i + 8).map(|s| u64::from_le_bytes(s.try_into().expect("8 байт"))).ok_or_else(|| bad("короткое сообщение"))
        };
        let u32_at = |b: &[u8], i: usize| -> io::Result<u32> {
            b.get(i..i + 4).map(|s| u32::from_le_bytes(s.try_into().expect("4 байта"))).ok_or_else(|| bad("короткое сообщение"))
        };
        Ok(match kind {
            0 if b.len() >= 64 => {
                let mut tip = [0; 32];
                tip.copy_from_slice(&b[16..48]);
                let work = u128::from_le_bytes(b[48..64].try_into().expect("16 байт"));
                Self::Hello { chain_id: u32_at(&b, 0)?, protocol: u32_at(&b, 4)?, height: u64_at(&b, 8)?, tip, work }
            }
            1 if b.len() == 12 => Self::GetBlocks { from: u64_at(&b, 0)?, count: u32_at(&b, 8)? },
            2 => Self::Block(b),
            3 => Self::Tx(b),
            4 if b.len() == 8 => Self::Ping(u64_at(&b, 0)?),
            5 if b.len() == 8 => Self::Pong(u64_at(&b, 0)?),
            6 if b.len().is_multiple_of(32) && b.len() / 32 <= MAX_LOCATOR => Self::Locator(hashes(&b)),
            8 if b.len() == 40 => Self::GetAccount { key: b[..32].try_into().expect("32 байта"), amount: u64_at(&b, 32)? },
            9 if b.len() == 64 => Self::Account { balance: u64_at(&b, 0)?, nonce: u64_at(&b, 8)?, fee: u64_at(&b, 16)?, height: u64_at(&b, 24)?, maturing: u64_at(&b, 32)?, unlock: u64_at(&b, 40)?, light_fee: u64_at(&b, 48)?, confirmed: u64_at(&b, 56)? },
            11 if b.len() == 33 => Self::GetTemplate { miner: b[..32].try_into().expect("32 байта"), algo: b[32] },
            12 if b.len() >= 32 => Self::Template { seed: b[..32].try_into().expect("32 байта"), block: b[32..].to_vec() },
            10 if b.len() <= 256 => Self::TxReply(String::from_utf8(b).map_err(|_| bad("не UTF-8"))?),
            7 if b.len() >= 8 && (b.len() - 8).is_multiple_of(32) => Self::Hashes { start: u64_at(&b, 0)?, hashes: hashes(&b[8..]) },
            13 if b.len() >= 32 => Self::SyncPut { mailbox: b[..32].try_into().expect("32 байта"), data: b[32..].to_vec() },
            14 if b.len() == 32 => Self::SyncGet { mailbox: b[..].try_into().expect("32 байта") },
            15 => {
                let mut parts = Vec::new();
                let mut i = 0;
                while i < b.len() {
                    let n = usize::from(u16::from_le_bytes(b.get(i..i + 2).ok_or_else(|| bad("короткое сообщение"))?.try_into().expect("2 байта")));
                    parts.push(b.get(i + 2..i + 2 + n).ok_or_else(|| bad("короткое сообщение"))?.to_vec());
                    i += 2 + n;
                }
                if parts.is_empty() {
                    return Err(bad("пустой ящик"));
                }
                let you = String::from_utf8(parts.remove(0)).map_err(|_| bad("не UTF-8"))?;
                Self::SyncBox { you, items: parts }
            }
            16 if b.is_empty() => Self::GetOffers,
            17 => {
                let mut items = Vec::new();
                let mut i = 0;
                while i < b.len() {
                    let n = usize::from(u16::from_le_bytes(b.get(i..i + 2).ok_or_else(|| bad("короткое сообщение"))?.try_into().expect("2 байта")));
                    items.push(b.get(i + 2..i + 2 + n).ok_or_else(|| bad("короткое сообщение"))?.to_vec());
                    i += 2 + n;
                }
                Self::Offers(items)
            }
            18 if b.len() == 42 => Self::GetHistory { key: b[..32].try_into().expect("32 байта"), before: u64_at(&b, 32)?, limit: u16::from_le_bytes([b[40], b[41]]) },
            19 => {
                let mut items = Vec::new();
                let mut i = 0;
                while i < b.len() {
                    let n = u32_at(&b, i)? as usize;
                    items.push(b.get(i + 4..i + 4 + n).ok_or_else(|| bad("короткое сообщение"))?.to_vec());
                    i += 4 + n;
                }
                Self::History(items)
            }
            20 if b.len() == 10 => Self::Listen { port: u16::from_le_bytes([b[0], b[1]]), id: u64_at(&b, 2)? },
            23 => Self::ChatPut(split(&b)?),
            24 if b.len() == 32 => Self::ChatGet { offer: b[..].try_into().expect("32 байта") },
            25 => Self::Chat(split(&b)?),
            26 => Self::MultiPut(split(&b)?),
            27 if b.len() == 32 => Self::MultiGet { key: b[..].try_into().expect("32 байта") },
            28 => Self::MultiList(split(&b)?),
            29 => Self::JoinPut(split(&b)?),
            30 if b.len() == 32 => Self::VaultGet { key: b[..].try_into().expect("32 байта") },
            31 => Self::Vaults(split(&b)?),
            32 if b.len() == 1 => Self::Unsupported(b[0]),
            33 if b.len() == 32 => Self::LockGet { key: b[..].try_into().expect("32 байта") },
            34 => Self::Locks(split(&b)?),
            35 if b.is_empty() => Self::GetSupply,
            36 if b.len() == 24 => {
                let n = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().expect("8 байт"));
                Self::Supply { height: n(0), circulating: n(8), burned: n(16) }
            }
            _ if kind > LAST_KIND => Self::Unknown(kind),
            21 if b.is_empty() => Self::GetAddrs,
            22 => {
                let mut list = Vec::new();
                let mut i = 0;
                while i < b.len() && list.len() < MAX_ADDRS {
                    let n = usize::from(b[i]);
                    let s = b.get(i + 1..i + 1 + n).ok_or_else(|| bad("короткое сообщение"))?;
                    list.push(String::from_utf8(s.to_vec()).map_err(|_| bad("не UTF-8"))?);
                    i += 1 + n;
                }
                Self::Addrs(list)
            }
            _ => return Err(bad("сообщение неверной длины")),
        })
    }

    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        let (kind, body) = self.encode();
        let mut frame = Vec::with_capacity(5 + body.len());
        frame.extend_from_slice(&(body.len() as u32 + 1).to_le_bytes());
        frame.push(kind);
        frame.extend_from_slice(&body);
        w.write_all(&frame)?;
        w.flush()
    }

    pub fn read(r: &mut impl Read, max_frame: u32) -> io::Result<Self> {
        let mut len = [0; 4];
        r.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len);
        if len == 0 || len > max_frame {
            return Err(bad("слишком большой кадр"));
        }
        let mut buf = vec![0; len as usize];
        r.read_exact(&mut buf)?;
        let kind = buf.remove(0);
        Self::decode(kind, buf)
    }
}

/// Соединение через SOCKS5-прокси (Tor: 127.0.0.1:9050), адрес — имя (в том числе .onion) и порт.
pub fn socks5_connect(proxy: &str, host: &str, port: u16) -> io::Result<std::net::TcpStream> {
    let mut s = std::net::TcpStream::connect(proxy)?;
    s.write_all(&[5, 1, 0])?; // версия 5, один способ: без пароля
    let mut r = [0; 2];
    s.read_exact(&mut r)?;
    if r != [5, 0] {
        return Err(bad("прокси не принял подключение"));
    }
    let name = host.as_bytes();
    if name.len() > 255 {
        return Err(bad("слишком длинное имя"));
    }
    let mut req = vec![5, 1, 0, 3, name.len() as u8];
    req.extend_from_slice(name);
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req)?;
    let mut head = [0; 4];
    s.read_exact(&mut head)?;
    if head[1] != 0 {
        return Err(bad("прокси не смог соединиться"));
    }
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut l = [0; 1];
            s.read_exact(&mut l)?;
            usize::from(l[0])
        }
        _ => return Err(bad("непонятный ответ прокси")),
    };
    let mut rest = vec![0; skip + 2];
    s.read_exact(&mut rest)?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_roundtrip_and_limits() {
        let msgs = [
            Msg::Hello { chain_id: 3, protocol: PROTOCOL, height: 9, tip: [7; 32], work: u128::MAX - 5 },
            Msg::GetBlocks { from: 5, count: 500 },
            Msg::Block(vec![1, 2, 3]),
            Msg::Tx(vec![4]),
            Msg::Ping(1),
            Msg::Pong(2),
            Msg::Locator(vec![[1; 32], [2; 32]]),
            Msg::Hashes { start: 7, hashes: vec![[3; 32]] },
            Msg::GetAccount { key: [4; 32], amount: 5 },
            Msg::Account { balance: 1, nonce: 2, fee: 3, height: 4, maturing: 5, unlock: 6, light_fee: 7, confirmed: 8 },
            Msg::TxReply("нет денег".into()),
            Msg::TxReply(String::new()),
            Msg::GetTemplate { miner: [7; 32], algo: 255 },
            Msg::Template { seed: [8; 32], block: vec![1, 2] },
            Msg::SyncPut { mailbox: [9; 32], data: vec![1, 2, 3] },
            Msg::SyncGet { mailbox: [9; 32] },
            Msg::ChatPut(vec![vec![1, 2], vec![]]),
            Msg::ChatGet { offer: [4; 32] },
            Msg::Chat(vec![vec![7; 300]]),
            Msg::MultiPut(vec![vec![1; 9]]),
            Msg::MultiGet { key: [6; 32] },
            Msg::MultiList(vec![vec![2; 400]]),
            Msg::JoinPut(vec![vec![3; 200]]),
            Msg::VaultGet { key: [7; 32] },
            Msg::Vaults(vec![vec![0; 40]]),
            Msg::Unsupported(77),
            Msg::LockGet { key: [7; 32] },
            Msg::Locks(vec![vec![0; 9], vec![1; 145]]),
            Msg::GetSupply,
            Msg::Supply { height: 1, circulating: 2, burned: u64::MAX },
            Msg::GetOffers,
            Msg::Listen { port: 9333, id: 77 },
            Msg::GetAddrs,
            Msg::Addrs(vec!["1.2.3.4:9333".into(), "5.6.7.8:9334".into()]),
            Msg::Offers(vec![vec![1, 2], vec![]]),
            Msg::GetHistory { key: [5; 32], before: 77, limit: 200 },
            Msg::History(vec![vec![1; 20], vec![]]),
            Msg::SyncBox { you: "1.2.3.4:5".into(), items: vec![vec![1], vec![]] },
        ];
        let mut buf = Vec::new();
        for m in &msgs {
            m.write(&mut buf).unwrap();
        }
        let mut r = &buf[..];
        for m in &msgs {
            assert_eq!(&Msg::read(&mut r, 1_000).unwrap(), m);
        }
        let mut big = Vec::new();
        Msg::Block(vec![0; 2_000]).write(&mut big).unwrap();
        assert!(Msg::read(&mut &big[..], 1_000).is_err(), "кадр больше лимита не читается");
        assert!(Msg::read(&mut &[2u8, 0, 0, 0, 9, 0][..], 1_000).is_err(), "неверная длина");
    }

    #[test]
    fn socks5_through_fake_proxy() {
        use std::net::TcpListener;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let t = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut g = [0; 3];
            c.read_exact(&mut g).unwrap();
            c.write_all(&[5, 0]).unwrap();
            let mut h = [0; 5];
            c.read_exact(&mut h).unwrap();
            let mut name = vec![0; usize::from(h[4]) + 2];
            c.read_exact(&mut name).unwrap();
            c.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
            c.write_all(b"ok").unwrap();
            String::from_utf8(name[..name.len() - 2].to_vec()).unwrap()
        });
        let mut s = socks5_connect(&addr, "abcdef.onion", 9333).unwrap();
        let mut ok = [0; 2];
        s.read_exact(&mut ok).unwrap();
        assert_eq!(&ok, b"ok");
        assert_eq!(t.join().unwrap(), "abcdef.onion");
    }

    /// Программа из будущего (J-136): новое сообщение и дописанный `Hello` не рвут связь.
    #[test]
    fn newer_peer_is_understood() {
        let mut b = Vec::new();
        let hello = Msg::Hello { chain_id: 3, protocol: PROTOCOL + 5, height: 9, tip: [7; 32], work: 1 };
        let (_, body) = hello.encode();
        b.extend((body.len() as u32 + 1 + 20).to_le_bytes());
        b.push(0);
        b.extend(body);
        b.extend([9; 20]);
        b.extend([5, 0, 0, 0, LAST_KIND + 1, 1, 2, 3, 4]);
        Msg::Ping(1).write(&mut b).unwrap();
        let mut r = &b[..];
        assert_eq!(Msg::read(&mut r, 1_000).unwrap(), hello);
        assert_eq!(Msg::read(&mut r, 1_000).unwrap(), Msg::Unknown(LAST_KIND + 1));
        assert_eq!(Msg::read(&mut r, 1_000).unwrap(), Msg::Ping(1), "следующее сообщение читается с начала");
        assert_eq!(Msg::Supply { height: 0, circulating: 0, burned: 0 }.encode().0, LAST_KIND, "новое сообщение — поднять LAST_KIND");
    }
}
