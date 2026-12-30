//! Данные для сайта с блоками (J-141, docs/WEB.md). Узел ищет только по высоте и по счёту, поэтому
//! шлюз сам читает блоки и помнит, на какой высоте какой хеш. Подробности берёт у узла по запросу.

use std::collections::HashMap;
use std::io;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use nxc_chain::{Block, LIGHT_ALGO, NodeOp, Tx, VaultAct};
use nxc_consensus::Params;
use nxc_consensus::amount::format_atoms;
use nxc_crypto::wallet_keys::{address, parse_address};
use nxc_p2p::app::{Reply, hex};
use nxc_wallet::{NodeClient, history_entry};

type Hash = [u8; 32];

const PAGE: usize = 25;
const TXS_PAGE: usize = 100;
const POLL: Duration = Duration::from_secs(3);
/// Соединение без дела дольше не держим: узел шлёт в него новые блоки (как в `main.rs`).
const IDLE: Duration = Duration::from_secs(10);

/// Сколько последних операций (не наград) показывать на главной.
const RECENT: usize = 12;
/// Сложнее этого телефону майнить бессмысленно (~150 хеш/с — больше 9 часов на блок): кнопка в кошельке
/// на сайте пропадает сама (J-142). Не правило сети — только подсказка странице.
const PHONE_MAX_DIFFICULTY: u128 = 5_000_000;

/// Строка списка блоков.
struct Row {
    hash: Hash,
    time: u64,
    algo: u8,
    miner: Option<Hash>,
    reward: u64,
    /// Кто отправил обычный перевод на чужой счёт — по записи на перевод (J-153).
    senders: Vec<Hash>,
    txs: Vec<Hash>,
    size: u64,
}

/// Указатель: блоки подряд с высоты `first`.
struct Index {
    first: u64,
    rows: std::collections::VecDeque<Row>,
    blocks: HashMap<Hash, u64>,
    txs: HashMap<Hash, u64>,
    /// Высота узла при последнем опросе.
    height: u64,
    /// Последние операции: высота, время, сама операция.
    recent: std::collections::VecDeque<(u64, u64, Tx)>,
    target_kp: Hash,
}

impl Index {
    fn new() -> Self {
        Self { first: 1, rows: Default::default(), blocks: HashMap::new(), txs: HashMap::new(), height: 0, recent: Default::default(), target_kp: [0xff; 32] }
    }

    /// Высота последнего известного блока.
    fn tip(&self) -> u64 {
        self.first + self.rows.len() as u64 - 1
    }

    fn row(&self, h: u64) -> Option<&Row> {
        self.rows.get(usize::try_from(h.checked_sub(self.first)?).ok()?)
    }

    /// Добавить следующий блок. `false` — он не продолжает известную цепь.
    fn push(&mut self, b: &Block) -> bool {
        let h = b.header.height;
        if h != self.tip() + 1 || self.rows.back().is_some_and(|r| r.hash != b.header.prev_hash) {
            return false;
        }
        let (miner, reward) = match b.txs.first() {
            Some(Tx::Coinbase { to, amount, .. }) => (Some(*to), *amount),
            _ => (None, 0),
        };
        let senders = b.txs.iter().filter_map(|t| match t {
            Tx::Transfer(x) if x.from != x.to && x.as_vault().is_none() => Some(x.from),
            _ => None,
        });
        let senders = senders.collect();
        let row = Row { hash: b.hash(), time: b.header.timestamp, algo: b.header.algo, miner, reward, senders, txs: b.txs.iter().map(Tx::id).collect(), size: b.size() };
        self.blocks.insert(row.hash, h);
        self.txs.extend(row.txs.iter().map(|t| (*t, h)));
        self.rows.push_back(row);
        self.target_kp = b.header.target_kp;
        // Ответы узлов на проверку — служебные, людям на главной не нужны.
        let shown = |t: &&Tx| !matches!(t, Tx::Coinbase { .. }) && !matches!(t, Tx::Node(n) if matches!(n.op, NodeOp::Proof { .. }));
        self.recent.extend(b.txs.iter().filter(shown).map(|t| (h, b.header.timestamp, t.clone())));
        let extra = self.recent.len().saturating_sub(RECENT);
        self.recent.drain(..extra);
        true
    }

    fn forget(&mut self, r: Option<Row>) {
        let Some(r) = r else { return };
        self.blocks.remove(&r.hash);
        for t in r.txs {
            self.txs.remove(&t);
        }
    }

    /// Ветка сменилась — убрать последний блок.
    fn pop(&mut self) {
        let r = self.rows.pop_back();
        self.forget(r);
        let tip = self.tip();
        self.recent.retain(|x| x.0 <= tip);
    }

    /// Узел таких старых блоков уже не хранит.
    fn drop_first(&mut self) {
        let r = self.rows.pop_front();
        self.first += 1;
        self.forget(r);
    }
}

pub struct Explorer {
    p: Params,
    node: String,
    index: Mutex<Index>,
    free: Mutex<Vec<(NodeClient, Instant)>>,
}

fn addr(k: &Hash) -> String {
    address(k).to_uppercase()
}

/// Сумма без пробелов между тысячами: её читают программы, пробелы расставит страница.
fn sum(r: Reply, k: &str, atoms: u64) -> Reply {
    r.str(k, &format_atoms(atoms).replace(' ', ""))
}

fn list(items: Vec<String>) -> String {
    format!("[{}]", items.join(","))
}

fn unhex(s: &str) -> Option<Hash> {
    let b = s.as_bytes();
    if b.len() != 64 || !b.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// Сколько в среднем попыток до блока: 2^256 / target (по старшим 128 битам).
fn difficulty(target: &Hash) -> u128 {
    let top = target.first_chunk::<16>().map_or(u128::MAX, |b| u128::from_be_bytes(*b));
    u128::MAX / top.max(1)
}

const fn algo(a: u8) -> &'static str {
    match a {
        0 => "RandomX",
        1 => "KawPoW",
        LIGHT_ALGO => "light",
        _ => "?",
    }
}

/// Транзакция без точки зрения: кто, кому, сколько.
fn tx_json(t: &Tx) -> Reply {
    let (kind, from, to, amount, fee, memo): (_, Option<Hash>, Option<Hash>, u64, u64, &[u8]) = match t {
        Tx::Coinbase { to, amount, .. } => ("reward", None, Some(*to), *amount, 0, &[]),
        Tx::Transfer(x) => {
            let kind = match x.as_vault().map(|v| &v.act) {
                Some(VaultAct::Add(_)) => "vault_add",
                Some(VaultAct::Remove) => "vault_remove",
                _ => "transfer",
            };
            (kind, Some(x.from), Some(x.to), x.amount, x.fee, &x.memo)
        }
        Tx::Node(n) => {
            // Вид и сумма — как в истории кошелька отправителя: второго описания не заводим.
            let e = history_entry(&n.from, t);
            let text: &[u8] = if let NodeOp::OfferOpen { text, .. } = &n.op { text } else { &[] };
            (e.kind, Some(n.from), e.peer, e.amount, n.fee, text)
        }
    };
    let mut r = sum(sum(Reply::ok().str("id", &hex(&t.id())).str("kind", kind), "amount", amount), "fee", fee);
    if let Some(k) = from {
        r = r.str("from", &addr(&k));
    }
    if let Some(k) = to {
        r = r.str("to", &addr(&k));
    }
    if !memo.is_empty() {
        r = r.str("memo", &std::str::from_utf8(memo).map_or_else(|_| hex_any(memo), String::from));
    }
    r
}

fn hex_any(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn row_json(h: u64, r: &Row) -> Reply {
    let j = Reply::ok().num("height", h).str("hash", &hex(&r.hash)).num("time", r.time).str("algo", algo(r.algo)).num("txs", r.txs.len() as u64).num("size", r.size);
    match r.miner {
        Some(m) => sum(j, "reward", r.reward).str("miner", &addr(&m)),
        None => j,
    }
}

fn not_found() -> Reply {
    Reply::err("not_found", "не найдено")
}

impl Explorer {
    pub fn new(p: Params, node: String) -> Self {
        Self { p, node, index: Mutex::new(Index::new()), free: Mutex::default() }
    }

    pub fn cleanup(&self) {
        self.free.lock().expect("соединения").retain(|(_, at)| at.elapsed() < IDLE);
    }

    /// Спросить узел: готовым соединением, а если оно уже закрыто — новым.
    fn with_node<T>(&self, f: impl Fn(&mut NodeClient) -> io::Result<T>) -> io::Result<T> {
        let old = self.free.lock().expect("соединения").pop().filter(|(_, at)| at.elapsed() < IDLE);
        if let Some((mut n, _)) = old
            && let Ok(v) = f(&mut n)
        {
            self.free.lock().expect("соединения").push((n, Instant::now()));
            return Ok(v);
        }
        let mut n = NodeClient::connect(&self.p, &self.node, None)?;
        let v = f(&mut n)?;
        self.free.lock().expect("соединения").push((n, Instant::now()));
        Ok(v)
    }

    /// Замки, где этот ключ — хозяин или получатель.
    pub fn locks(&self, key: &Hash) -> io::Result<nxc_wallet::ChainLocks> {
        self.with_node(|n| n.locks(key))
    }

    /// Следить за цепью; не возвращается.
    pub fn follow(&self) {
        let mut said = false;
        loop {
            let r = NodeClient::connect(&self.p, &self.node, None).and_then(|mut n| {
                loop {
                    self.step(&mut n)?;
                    said = false;
                    std::thread::sleep(POLL);
                }
            });
            if let (Err::<(), _>(e), false) = (r, said) {
                eprintln!("блоки не читаются, пробую снова: {e}");
                said = true;
            }
            std::thread::sleep(POLL);
        }
    }

    /// Догнать узел: дочитать новые блоки, при смене ветки — отступить.
    fn step(&self, n: &mut NodeClient) -> io::Result<()> {
        let height = n.account(&[0; 32], 0)?.height;
        // Полный узел хранит последние `history_keep_blocks` блоков (SPEC 4.3).
        let oldest = (height + 1).saturating_sub(self.p.history_keep_blocks).max(1);
        {
            let mut i = self.index.lock().expect("указатель");
            i.height = height;
            while !i.rows.is_empty() && i.tip() > height {
                i.pop();
            }
            while !i.rows.is_empty() && i.first < oldest {
                i.drop_first();
            }
            if i.rows.is_empty() {
                i.first = oldest;
            }
        }
        loop {
            let tip = self.index.lock().expect("указатель").tip();
            if tip >= height {
                return Ok(());
            }
            let got = n.blocks(&self.p, tip + 1, (height - tip).min(self.p.sync_range_blocks))?;
            let mut i = self.index.lock().expect("указатель");
            if got.is_empty() {
                return Ok(());
            }
            for b in &got {
                if !i.push(b) {
                    // Первый же не подошёл — наш последний блок уже не в цепи.
                    i.pop();
                    break;
                }
            }
        }
    }

    /// `path` — после `/api/`; `query` — число после `?before=` или `?from=`.
    pub fn answer(&self, path: &str, query: u64) -> (u16, String) {
        let (what, arg) = path.split_once('/').unwrap_or((path, ""));
        let r = match what {
            "status" => Ok(self.status()),
            "supply" => self.supply(),
            "blocks" => Ok(self.blocks(query)),
            "block" => self.block(arg, query),
            "tx" => self.tx(arg),
            "address" => self.account(arg, query),
            _ => Ok(not_found()),
        };
        match r {
            Ok(r) if r.is_ok() => (200, r.line(None)),
            Ok(r) => (404, r.line(None)),
            Err(e) => {
                eprintln!("узел не ответил: {e}");
                (502, Reply::err("node_offline", "узел не ответил").line(None))
            }
        }
    }

    /// Сколько обычных блоков нашёл этот адрес и сколько сделал переводов на чужие счета (J-153).
    pub fn activity(&self, who: &Hash) -> (u64, u64) {
        let i = self.index.lock().expect("указатель");
        let mined = i.rows.iter().filter(|r| r.algo != LIGHT_ALGO && r.miner == Some(*who)).count();
        let sent = i.rows.iter().flat_map(|r| &r.senders).filter(|s| *s == who).count();
        (mined as u64, sent as u64)
    }

    /// Коротко о сети: одного запроса хватает, чтобы понять, что она жива.
    fn status(&self) -> Reply {
        let i = self.index.lock().expect("указатель");
        let last = i.rows.back();
        let time = last.map_or(0, |r| r.time);
        let d = difficulty(&i.target_kp);
        Reply::ok()
            .str("network", self.p.name)
            .num("height", i.height)
            .str("hash", &last.map(|r| hex(&r.hash)).unwrap_or_default())
            .num("time", time)
            .num("block_seconds", self.p.block_time_secs)
            .num("launch_time", self.p.genesis_time)
            .num("maturity", self.p.coinbase_maturity)
            .num("kawpow_difficulty", d)
            // С этого времени следующий блок можно искать любым алгоритмом (SPEC 3.2).
            .num("any_algo_at", i.rows.iter().rev().find(|r| r.algo != LIGHT_ALGO).map_or(self.p.genesis_time, |r| r.time) + self.p.fallback_after)
            .bool("phone_mining", d <= PHONE_MAX_DIFFICULTY)
    }

    fn supply(&self) -> io::Result<Reply> {
        let (height, circulating, burned) = self.with_node(NodeClient::supply)?;
        Ok(sum(sum(sum(Reply::ok().num("height", height), "circulating", circulating), "burned", burned), "max", self.p.supply_cap))
    }

    fn blocks(&self, before: u64) -> Reply {
        let i = self.index.lock().expect("указатель");
        let top = if before == 0 { i.tip() + 1 } else { before.min(i.tip() + 1) };
        let rows: Vec<String> = (i.first..top).rev().take(PAGE).filter_map(|h| Some(row_json(h, i.row(h)?).object())).collect();
        let next = if top > i.first + PAGE as u64 { top - PAGE as u64 } else { 0 };
        let r = Reply::ok().str("network", self.p.name).num("height", i.height).num("indexed", i.tip()).num("next", next);
        // Сутки считаем от последнего блока: часов у цепи нет, а в тихой сети «за сутки» было бы пусто.
        let last = i.rows.back().map_or(0, |r| r.time);
        let day = i.rows.iter().rev().take_while(|r| r.time + 86_400 > last);
        let (blocks, txs) = day.fold((0u64, 0u64), |(b, t), r| (b + 1, t + r.txs.len() as u64));
        let recent = if before == 0 { i.recent.iter().rev().map(|(h, time, t)| tx_json(t).num("height", *h).num("time", *time).object()).collect() } else { Vec::new() };
        r.raw("recent", list(recent)).num("time", last).num("day_blocks", blocks).num("day_txs", txs).num("txs", i.txs.len() as u64).raw("items", list(rows))
    }

    fn find_block(&self, h: u64) -> io::Result<Option<Block>> {
        if self.index.lock().expect("указатель").row(h).is_none() {
            return Ok(None);
        }
        Ok(self.with_node(|n| n.blocks(&self.p, h, 1))?.pop())
    }

    fn block(&self, arg: &str, from: u64) -> io::Result<Reply> {
        let h = match unhex(arg) {
            Some(x) => self.index.lock().expect("указатель").blocks.get(&x).copied(),
            None => arg.parse().ok(),
        };
        let Some(b) = h.map_or(Ok(None), |h| self.find_block(h))? else { return Ok(not_found()) };
        let (r, tip) = {
            let i = self.index.lock().expect("указатель");
            let Some(row) = i.row(b.header.height) else { return Ok(not_found()) };
            (row_json(b.header.height, row), i.tip())
        };
        let from = usize::try_from(from).unwrap_or(usize::MAX);
        let txs = b.txs.iter().skip(from).take(TXS_PAGE).map(|t| tx_json(t).object()).collect();
        let next = if b.txs.len() > from.saturating_add(TXS_PAGE) { from + TXS_PAGE } else { 0 };
        Ok(r.str("prev", &hex(&b.header.prev_hash)).num("tip", tip).num("next", next as u64).raw("items", list(txs)))
    }

    fn tx(&self, arg: &str) -> io::Result<Reply> {
        let Some(id) = unhex(arg) else { return Ok(not_found()) };
        let Some(h) = self.index.lock().expect("указатель").txs.get(&id).copied() else { return Ok(not_found()) };
        let Some(b) = self.find_block(h)? else { return Ok(not_found()) };
        // Ветка могла смениться между поиском и чтением.
        let Some(t) = b.txs.iter().find(|t| t.id() == id) else { return Ok(not_found()) };
        let tip = self.index.lock().expect("указатель").tip();
        Ok(tx_json(t).num("height", h).num("time", b.header.timestamp).num("tip", tip.max(h)).num("size", t.size()))
    }

    fn account(&self, arg: &str, before: u64) -> io::Result<Reply> {
        let Some(key) = parse_address(arg) else { return Ok(Reply::err("bad_address", "адрес с ошибкой")) };
        let (a, items) = self.with_node(|n| Ok((n.account(&key, 0)?, n.history(&self.p, &key, before, PAGE as u16)?)))?;
        let next = if items.len() < PAGE { 0 } else { items.last().map_or(0, |x| x.0) };
        let rows = items
            .iter()
            .map(|(h, time, t)| {
                let e = history_entry(&key, t);
                let r = sum(sum(Reply::ok().str("id", &hex(&t.id())).str("kind", e.kind).num("height", *h).num("time", *time), "amount", e.amount), "fee", e.fee);
                match e.peer {
                    Some(p) => r.str("peer", &addr(&p)),
                    None => r,
                }
                .object()
            })
            .collect();
        Ok(sum(sum(Reply::ok().str("address", &addr(&key)), "balance", a.balance), "maturing", a.maturing).num("sent", a.confirmed).num("next", next).raw("items", list(rows)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_chain::{Chain, Header};
    use nxc_consensus::params::REGTEST;

    fn block(height: u64, prev: Hash, who: u8) -> Block {
        let template = *Chain::new(REGTEST.clone(), 1).tip_header();
        let header = Header { height, prev_hash: prev, timestamp: 1_000 * height + u64::from(who), ..template };
        Block { header, txs: vec![Tx::Coinbase { chain_id: REGTEST.chain_id, height, to: [who; 32], amount: 5 }] }
    }

    /// Поиск следует за сменой ветки: снятый блок и его переводы больше не находятся.
    #[test]
    fn index_follows_reorg_and_forgets() {
        let e = Explorer::new(REGTEST.clone(), String::new());
        let (a, x) = (block(1, [0; 32], 1), block(2, [9; 32], 1));
        let (b, c) = (block(2, a.hash(), 1), block(2, a.hash(), 2));
        {
            let mut i = e.index.lock().unwrap();
            assert!(i.push(&a) && !i.push(&x) && i.push(&b));
            assert_eq!((i.tip(), i.txs.get(&b.txs[0].id()), i.blocks.get(&b.hash())), (2, Some(&2), Some(&2)));
            i.pop();
            assert!(i.push(&c));
            assert_eq!((i.txs.get(&b.txs[0].id()), i.blocks.get(&b.hash()), i.blocks.get(&c.hash())), (None, None, Some(&2)));
            i.drop_first();
            assert_eq!((i.first, i.tip(), i.blocks.len(), i.txs.len()), (2, 2, 1, 1));
            assert!(i.row(1).is_none() && i.row(3).is_none() && i.row(0).is_none());
        }
        let (code, s) = e.answer("blocks", 0);
        assert!(code == 200 && s.contains("\"height\":2") && s.contains(&hex(&c.hash())), "{s}");
        let (code, s) = e.answer("status", 0);
        assert!(code == 200 && s.contains("\"kawpow_difficulty\":12000000000,") && s.contains("\"phone_mining\":false"), "{s}");
        let hard = nxc_consensus::chainwork::target_from_difficulty(12_000_000_000);
        assert_eq!(difficulty(&hard), 12_000_000_000);
        assert!(sum(Reply::ok(), "x", 1_234_567 * 100_000_000).object().contains("\"1234567.00000000\""), "без пробелов");
        for bad in ["tx/zz", "block/99", "block/-1", "block/", "address/M1", "x", "", &format!("tx/{}", "ы".repeat(32))] {
            assert_eq!(e.answer(bad, 0).0, 404, "{bad}");
        }
    }
}
