//! Сетевой узел Cynix (J-034): обычный TCP между узлами, синхронизация блоков,
//! рассылка блоков и транзакций, выход через Tor (SOCKS5), защита из `nxc-p2p`.
//!
//! ```text
//! nxc-node [--net regtest|testnet|mainnet] [--listen 0.0.0.0:9333] [--peer host:port]...
//!          [--socks 127.0.0.1:9050] [--data DIR] [--node-key СЛОВА] [--mine --mine-every-ms 1000 --dev-clock]
//!          [--exit-at-height N] [--quit-after-secs S] [--app] [--no-seeds]
//! ```
//! Без `--peer` узел подключается к адресам из параметров сети (`seed_peers`, J-055);
//! `--launch-lists gifts.txt raffle.txt` — кому платит первый блок, из файлов шлюза (J-162, день запуска).
//! `--no-seeds` — не подключаться (для узла, который сам в этом списке).
//! `--app` — узел принимает команды по строкам из окна или терминала: `status`, `peers`, `nodes`,
//! `node_status`, `stop` (docs/APP.md, J-050). Журнал тогда идёт в stderr.
//! `--mine` без проверки работы (PoW появится в `nxc-pow`) — только для тестовых сетей.
//! `--dev-clock` разрешает метки из «будущего», чтобы быстро выпускать блоки по 120 с.
//!
//! Синхронизация (SPEC 7.2, J-038): узел шлёт самому тяжёлому пиру локатор (свои хеши назад по
//! цепи), получает список хешей после общего блока — это план. Остальные пиры присылают свои
//! хеши; качаем только у тех, чьи хеши совпали с планом. Недостающее режется на куски, каждому
//! пиру выдаётся до `sync_in_flight` кусков без ожидания; кусок без движения отдаётся другому.

mod chat;
mod multi;
mod fill;
mod discovery;
mod service;
mod store;


use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufReader;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nxc_chain::{Accepted, Block, BlockError, Chain, Tx};
use nxc_consensus::Params;
use nxc_consensus::algo::Algo;
use nxc_consensus::params::{MAINNET, REGTEST, TESTNET};
use nxc_crypto::{Hash, PublicKey, hash};
use nxc_p2p::join::Join;
use nxc_p2p::{RateLimit, Verdict};
use nxc_pow::Pows;

use nxc_p2p::proto::{MAX_LOCATOR, MIN_PROTOCOL, Msg, PROTOCOL, socks5_connect};

struct Peer {
    addr: String,
    writer: Mutex<TcpStream>,
    height: AtomicU64,
    work: Mutex<u128>,
    /// До какой высоты хеши пира совпали с планом; 0 — не сверены (у пира ничего не качаем).
    agrees_to: AtomicU64,
    /// Прислал приветствие — это узел, а не кошелёк или майнер (им приветствие не нужно).
    is_node: std::sync::atomic::AtomicBool,
}

impl Peer {
    fn send(&self, m: &Msg) {
        let _ = m.write(&mut *self.writer.lock().expect("запись"));
    }
}

/// Кусок `from..=end`, выданный пиру; `last` — когда от него пришёл последний блок.
struct Range {
    peer: u64,
    end: u64,
    last: Instant,
}

/// План синхронизации: хеши основной цепи самого тяжёлого пира, начиная с высоты `start`.
struct Plan {
    start: u64,
    hashes: Vec<Hash>,
    /// Следующая высота, которую отдаём в цепь (блоки подаются строго по порядку).
    next: u64,
    /// Первая высота, ещё не выданная ни одному пиру.
    cursor: u64,
    ranges: BTreeMap<u64, Range>,
    /// Зависшие куски, ждут другого пира.
    retry: Vec<(u64, u64)>,
    /// Пришедшие раньше очереди: высота → (байты, пир).
    got: HashMap<u64, (Vec<u8>, u64)>,
    /// Кому уже послали локатор для сверки.
    asked: HashSet<u64>,
    /// Сколько блоков пришло от каждого пира (для отчёта).
    served: BTreeMap<String, u64>,
    began: Instant,
}

impl Plan {
    fn end(&self) -> u64 {
        self.start + self.hashes.len() as u64
    }
}

/// Ящик синхронизации → (когда положили, зашифрованные байты).
type Mailboxes = HashMap<[u8; 32], Vec<(Instant, Vec<u8>)>>;

struct Node {
    p: Params,
    chain: Mutex<Chain>,
    peers: Mutex<HashMap<u64, Arc<Peer>>>,
    next_id: AtomicU64,
    dev_clock: bool,
    started: Instant,
    /// Хранение на диске (`--data`, J-052). Порядок блокировок: `chain` раньше `store`.
    store: Mutex<Option<store::Store>>,
    /// Порядок блокировок: `sync` раньше `chain`.
    sync: Mutex<Option<Plan>>,
    /// Когда последний раз просили хеши у самого тяжёлого пира (без плана).
    asked_at: Mutex<Option<Instant>>,
    /// Ключ полного узла (`--node-key`): узел сам отвечает на проверки хранения (J-044).
    node_key: Mutex<Option<nxc_crypto::Keypair>>,
    /// Высота, на которой последний раз пробовали ответить.
    proved_at: AtomicU64,
    /// Ящики синхронизации устройств (J-079): ящик → (когда положили, зашифрованные байты).
    mailboxes: Mutex<Mailboxes>,
    /// Чат сделок (J-127). Порядок блокировок: `chain` раньше `chats`.
    chats: Mutex<chat::Chats>,
    /// Запросы на подпись (SPEC 2.5). Порядок блокировок: `chain` раньше `requests`.
    requests: Mutex<multi::Requests>,
    /// Рынок: какие кошельки открывали или принимали предложения с этого IP (J-083, правило узла, не сети).
    market_ips: Mutex<HashMap<std::net::IpAddr, std::collections::HashSet<[u8; 32]>>>,
    /// Поиск пиров (J-116): адресная книга, исходящие соединения, свой номер и порт.
    net: discovery::Net,
    /// Слежка за адресами и уведомления (J-122).
    watch: service::WatchCell,
}

fn unix_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// Режим `--app`: stdout занят ответами окну, журнал — в stderr.
static APP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn log(msg: &str) {
    if APP.load(Ordering::Relaxed) {
        eprintln!("[{}] {msg}", unix_ms());
    } else {
        println!("[{}] {msg}", unix_ms());
    }
}

impl Node {
    fn now(&self) -> u64 {
        if self.dev_clock { u64::MAX / 4 } else { (unix_ms() / 1_000) as u64 }
    }

    fn stall(&self) -> Duration {
        Duration::from_millis(self.p.sync_stall_ms)
    }

    fn hello(&self) -> Msg {
        let c = self.chain.lock().expect("цепь");
        let tip = c.tip();
        Msg::Hello { chain_id: self.p.chain_id, protocol: PROTOCOL, height: c.height(), tip, work: c.work(&tip).unwrap_or(0) }
    }

    /// Наши хеши от вершины назад: 10 подряд, дальше шаг удваивается; последний — genesis.
    fn locator(&self) -> Msg {
        let c = self.chain.lock().expect("цепь");
        let (mut h, mut step, mut v) = (c.height(), 1u64, Vec::new());
        while v.len() < MAX_LOCATOR - 1 && h > 0 {
            v.extend(c.main_id(h));
            if v.len() >= 10 {
                step *= 2;
            }
            h = h.saturating_sub(step);
        }
        v.extend(c.main_id(0));
        Msg::Locator(v)
    }

    /// Ответ на локатор: хеши нашей основной цепи после последнего общего блока.
    fn hashes_after(&self, locator: &[Hash]) -> Msg {
        let c = self.chain.lock().expect("цепь");
        let fork = locator.iter().find(|id| c.is_main(id)).and_then(|id| c.block(id)).map_or(0, |b| b.header.height);
        let last = c.height().min(fork + self.p.sync_hashes_per_reply);
        Msg::Hashes { start: fork + 1, hashes: (fork + 1..=last).filter_map(|h| c.main_id(h)).collect() }
    }

    fn broadcast(&self, msg: &Msg, except: Option<u64>) {
        let peers: Vec<(u64, Arc<Peer>)> = self.peers.lock().expect("пиры").iter().map(|(k, v)| (*k, v.clone())).collect();
        for (id, peer) in peers {
            if Some(id) != except {
                peer.send(msg);
            }
        }
    }

    /// Записки чата от кошелька или узла (J-127): берём только от участников живых сделок, новые
    /// пересылаем остальным. Уже известные не пересылаются — рассылка не ходит по кругу.
    fn on_chat(&self, items: &[Vec<u8>], from: u64) -> Result<(), chat::Forged> {
        let notes: Vec<nxc_p2p::chat::Note> = {
            let c = self.chain.lock().expect("цепь");
            let member = |n: &nxc_p2p::chat::Note| c.state.offer(&n.offer).is_some_and(|o| o.owner == n.from || o.taker == Some(n.from));
            items.iter().filter_map(|b| nxc_p2p::chat::Note::decode(b)).filter(member).collect()
        };
        let now = (unix_ms() / 1_000) as u64;
        let mut fresh = Vec::new();
        {
            let mut chats = self.chats.lock().expect("чаты");
            for n in notes {
                let bytes = n.encode();
                if chats.add(&self.p, n, now)? {
                    fresh.push(bytes);
                }
            }
        }
        if !fresh.is_empty() {
            self.broadcast(&Msg::ChatPut(fresh), Some(from));
        }
        Ok(())
    }

    /// Запросы на подпись (SPEC 2.5): новые и дополненные подписями пересылаем остальным.
    fn on_requests(&self, items: &[Vec<u8>], from: u64) -> Result<(), multi::Forged> {
        let c = self.chain.lock().expect("цепь");
        let list: Vec<_> = items.iter().filter_map(|b| multi::decode(&self.p, b)).filter(|(_, t)| c.request_open(t)).collect();
        drop(c);
        let now = (unix_ms() / 1_000) as u64;
        let mut fresh = Vec::new();
        for (seen, t) in list {
            fresh.extend(self.requests.lock().expect("запросы").add(&self.p, seen, t, now)?);
        }
        if !fresh.is_empty() {
            self.broadcast(&Msg::MultiPut(fresh), Some(from));
        }
        Ok(())
    }

    /// Заявки на вход в сейфы (SPEC 2.6): сейф есть, человек ещё не в нём.
    fn on_joins(&self, items: &[Vec<u8>], from: u64) -> Result<(), multi::Forged> {
        let c = self.chain.lock().expect("цепь");
        let list: Vec<_> = items.iter().filter_map(|b| Join::decode(b)).filter(|j| c.state.vault(&j.vault).is_some_and(|v| !v.has(&j.key))).map(|j| (c.state.account(&j.key).balance > 0, j)).collect();
        drop(c);
        let now = (unix_ms() / 1_000) as u64;
        let mut fresh = Vec::new();
        for (funded, j) in list {
            let bytes = j.encode();
            if self.requests.lock().expect("запросы").add_join(&self.p, j, now, funded)? {
                fresh.push(bytes);
            }
        }
        if !fresh.is_empty() {
            self.broadcast(&Msg::JoinPut(fresh), Some(from));
        }
        Ok(())
    }

    /// Время цепи и замки ключа (или замок с этим номером); свои — первыми: чужих могут насыпать.
    fn locks_of(&self, key: &PublicKey) -> Vec<Vec<u8>> {
        let c = self.chain.lock().expect("цепь");
        let mut list: Vec<_> = c.state.locks().filter(|(id, l)| *id == key || l.owner == *key || l.to == *key).collect();
        list.sort_by_key(|(_, l)| (l.owner != *key, std::cmp::Reverse(l.amount)));
        let time = [&[0][..], &c.chain_time().to_le_bytes()].concat();
        std::iter::once(time).chain(list.iter().take(1_000).map(|(id, l)| [&[1][..], *id, &l.bytes()].concat())).collect()
    }

    /// Сейфы ключа: где он участник, куда просится, или сейф с этим адресом — с заявками.
    fn vaults_of(&self, key: &PublicKey) -> Vec<Vec<u8>> {
        let c = self.chain.lock().expect("цепь");
        let r = self.requests.lock().expect("запросы");
        let asked: HashSet<Hash> = r.joins(|j| j.key == *key).iter().map(|j| j.vault).collect();
        let list: Vec<_> = c.state.vaults().filter(|(a, v)| *a == key || v.has(key) || asked.contains(*a)).take(200).collect();
        // Чужие заявки видят участники; просящемуся — только своя.
        let joins = r.joins(|j| j.key == *key || list.iter().any(|(a, v)| **a == j.vault && v.has(key)));
        let mut left = self.p.max_block_bytes as usize;
        let items = list.iter().map(|(a, v)| [&[0][..], *a, &v.bytes()].concat()).chain(joins.iter().map(|j| [&[1][..], &j.encode()].concat()));
        items.take_while(|b| { let ok = b.len() + 2 <= left; left = left.saturating_sub(b.len() + 2); ok }).collect()
    }

    fn max_frame(&self) -> u32 {
        self.p.max_block_bytes as u32 + 1_024
    }

    fn decode(&self, bytes: &[u8]) -> Result<Block, String> {
        Block::decode(bytes, self.p.max_block_bytes as usize, self.p.max_memo_bytes as usize).map_err(|e| format!("неразборчивый блок: {e:?}"))
    }

    /// Проверить блок, добавить в цепь и, если принят, дописать на диск.
    fn submit(&self, block: Block) -> Result<Result<Accepted, BlockError>, String> {
        let result = {
            let mut c = self.chain.lock().expect("цепь");
            let r = c.submit(block, self.now());
            if matches!(r, Ok(Accepted::Extended | Accepted::Reorg { .. }))
                && let Some(st) = self.store.lock().expect("диск").as_mut()
            {
                st.save(&c)?;
            }
            r
        };
        if let Ok(Accepted::Reorg { depth }) = result {
            log(&format!("переключение на более тяжёлую ветку, отменено обычных блоков: {depth}"));
        }
        if let Ok(Accepted::DeepReorgRefused { depth }) = result {
            log(&format!("ВНИМАНИЕ: более тяжёлая ветка расходится на {depth} обычных блоков — возможен раскол сети"));
        }
        Ok(result)
    }

    /// Блок от пира `from` (или свой, если `None`).
    fn on_block(&self, bytes: Vec<u8>, from: Option<(u64, &Peer)>) -> Result<(), String> {
        let block = self.decode(&bytes)?;
        let (height, id) = (block.header.height, block.hash());
        if let Some((pid, peer)) = from {
            peer.height.fetch_max(height, Ordering::Relaxed);
            let (taken, tip) = self.take_planned(height, id, &bytes, pid, &peer.addr);
            // План докачан — объявить соседям новую вершину, чтобы они тоже спросили хеши.
            if let Some(tip) = tip {
                self.broadcast(&Msg::Block(tip), Some(pid));
            }
            if taken {
                return Ok(());
            }
        }
        match self.submit(block)? {
            Ok(Accepted::Extended | Accepted::Reorg { .. }) => {
                if height.is_multiple_of(100) || from.is_none() {
                    log(&format!("высота {height}"));
                }
                if from.is_some() {
                    log(&format!("получен блок {height}"));
                }
                self.broadcast(&Msg::Block(bytes), from.map(|f| f.0));
                Ok(())
            }
            // Не знаем родителя — значит, отстали или ушли на другую ветку: `tick` спросит хеши.
            Ok(_) | Err(BlockError::Duplicate | BlockError::UnknownParent) => Ok(()),
            Err(e) => Err(format!("невалидный блок {height}: {e:?}")),
        }
    }

    /// Блок из плана синхронизации: сложить в очередь и отдать в цепь всё, что стало по порядку.
    /// Возвращает (блок взят планом, вершина для объявления — если план докачан).
    fn take_planned(&self, height: u64, id: Hash, bytes: &[u8], pid: u64, addr: &str) -> (bool, Option<Vec<u8>>) {
        let mut s = self.sync.lock().expect("план");
        let Some(plan) = s.as_mut() else { return (false, None) };
        if height < plan.next || height >= plan.end() || plan.hashes[(height - plan.start) as usize] != id {
            return (false, None);
        }
        if let Some((_, r)) = plan.ranges.range_mut(..=height).next_back().filter(|(_, r)| r.end >= height) {
            r.last = Instant::now();
        }
        *plan.served.entry(addr.to_string()).or_default() += 1;
        plan.got.insert(height, (bytes.to_vec(), pid));
        while let Some((b, sender)) = plan.got.remove(&plan.next) {
            let ok = self.decode(&b).and_then(|block| self.submit(block));
            match ok {
                Ok(Ok(_) | Err(BlockError::Duplicate)) => {
                    plan.next += 1;
                    if plan.next == plan.end() {
                        return (true, Some(b));
                    }
                }
                bad => {
                    log(&format!("блок {} из плана не прошёл проверку ({bad:?}) — план отменён, отправитель отключён", plan.next));
                    if let Some(p) = self.peers.lock().expect("пиры").get(&sender) {
                        let _ = p.writer.lock().expect("запись").shutdown(Shutdown::Both);
                    }
                    *s = None;
                    return (true, None);
                }
            }
        }
        (true, None)
    }

    /// Ответ пира на локатор: создать план или сверить с ним хеши пира.
    fn on_hashes(&self, pid: u64, peer: &Peer, start: u64, hashes: Vec<Hash>) {
        let mut s = self.sync.lock().expect("план");
        match s.as_mut() {
            None => {
                // Пропускаем то, что у нас уже есть.
                let known = {
                    let c = self.chain.lock().expect("цепь");
                    hashes.iter().take_while(|h| c.block(h).is_some()).count()
                };
                if known == hashes.len() {
                    return;
                }
                let start = start + known as u64;
                let hashes = hashes[known..].to_vec();
                for p in self.peers.lock().expect("пиры").values() {
                    p.agrees_to.store(0, Ordering::Relaxed);
                }
                peer.agrees_to.store(start + hashes.len() as u64 - 1, Ordering::Relaxed);
                log(&format!("план: {} блоков с высоты {start}, по хешам пира {}", hashes.len(), peer.addr));
                *s = Some(Plan {
                    start,
                    hashes,
                    next: start,
                    cursor: start,
                    ranges: BTreeMap::new(),
                    retry: Vec::new(),
                    got: HashMap::new(),
                    asked: HashSet::from([pid]),
                    served: BTreeMap::new(),
                    began: Instant::now(),
                });
            }
            Some(plan) => {
                let (lo, hi) = (start.max(plan.start), (start + hashes.len() as u64).min(plan.end()));
                if lo >= hi {
                    return;
                }
                let same = (lo..hi).all(|h| hashes[(h - start) as usize] == plan.hashes[(h - plan.start) as usize]);
                if same {
                    peer.agrees_to.store(hi - 1, Ordering::Relaxed);
                    log(&format!("хеши пира {} совпали с планом до высоты {}", peer.addr, hi - 1));
                } else {
                    log(&format!("хеши пира {} НЕ совпали с планом — у него не качаем", peer.addr));
                }
            }
        }
    }

    /// Раз в 50 мс: попросить хеши, раздать куски, забрать зависшие, закончить план.
    fn tick(&self) {
        let peers: Vec<(u64, Arc<Peer>)> = self.peers.lock().expect("пиры").iter().map(|(k, v)| (*k, v.clone())).collect();
        // Отправляем после снятия блокировки плана: запись в сокет может ждать, а план нужен
        // потоку чтения — иначе два узла, качающие друг у друга, могут застрять навсегда.
        let mut out: Vec<(Arc<Peer>, Msg)> = Vec::new();
        self.plan_step(&peers, &mut out);
        self.prove_storage();
        for (p, m) in out {
            p.send(&m);
        }
    }

    fn plan_step(&self, peers: &[(u64, Arc<Peer>)], out: &mut Vec<(Arc<Peer>, Msg)>) {
        let mut s = self.sync.lock().expect("план");
        let Some(plan) = s.as_mut() else {
            drop(s);
            self.ask_heaviest(peers, out);
            return;
        };
        // Сверка: локатор всем пирам, у кого ещё не спрашивали.
        if !peers.iter().all(|(id, _)| plan.asked.contains(id)) {
            let loc = self.locator();
            for (id, p) in peers {
                if plan.asked.insert(*id) {
                    out.push((p.clone(), loc.clone()));
                }
            }
        }
        // Готовые куски убрать; зависшие и брошенные (пир отключился) — в повтор.
        let alive: HashSet<u64> = peers.iter().map(|(id, _)| *id).collect();
        let stall = self.stall();
        let next = plan.next;
        let mut back = Vec::new();
        plan.ranges.retain(|&from, r| {
            if r.end < next {
                return false;
            }
            if !alive.contains(&r.peer) || r.last.elapsed() > stall {
                back.push((from.max(next), r.end, r.peer));
                return false;
            }
            true
        });
        for (from, end, pid) in back {
            let who = peers.iter().find(|(id, _)| *id == pid).map_or("отключён".into(), |(_, p)| p.addr.clone());
            log(&format!("кусок {from}..{end} завис ({who}) — отдаю другому пиру"));
            plan.retry.push((from, end));
        }
        // Раздать куски: каждому сверенному пиру — до sync_in_flight штук.
        let senders: Vec<&(u64, Arc<Peer>)> = peers.iter().filter(|(_, p)| p.agrees_to.load(Ordering::Relaxed) >= plan.next).collect();
        if senders.is_empty() && !plan.ranges.is_empty() {
            return;
        }
        if senders.is_empty() && plan.began.elapsed() > stall {
            log("никто из пиров не может отдать план — план отменён");
            *s = None;
            return;
        }
        let end = plan.end();
        let left = end.saturating_sub(plan.cursor);
        // Чем больше осталось, тем больше пиров занято сразу: кусок = остаток / число пиров.
        let size = left.div_ceil(senders.len().max(1) as u64).clamp(1, self.p.sync_range_blocks);
        for (id, p) in senders {
            let agrees = p.agrees_to.load(Ordering::Relaxed);
            while (plan.ranges.values().filter(|r| r.peer == *id).count() as u64) < self.p.sync_in_flight {
                let pick = if let Some(i) = plan.retry.iter().position(|&(_, e)| e <= agrees) {
                    Some(plan.retry.swap_remove(i))
                } else if plan.cursor < end && plan.cursor <= agrees && plan.cursor < plan.next + self.p.sync_window_blocks {
                    let e = (plan.cursor + size - 1).min(end - 1).min(agrees);
                    let r = (plan.cursor, e);
                    plan.cursor = e + 1;
                    Some(r)
                } else {
                    None
                };
                let Some((from, e)) = pick else { break };
                out.push((p.clone(), Msg::GetBlocks { from, count: (e - from + 1) as u32 }));
                plan.ranges.insert(from, Range { peer: *id, end: e, last: Instant::now() });
            }
        }
        if plan.next >= end {
            let served: Vec<String> = plan.served.iter().map(|(a, n)| format!("{a}: {n}")).collect();
            log(&format!(
                "синхронизировано до {} за {} мс; блоков от пиров — {}",
                end - 1,
                plan.began.elapsed().as_millis(),
                served.join(", ")
            ));
            *s = None;
            // Сразу проверить, не ушла ли сеть дальше, пока качали.
            *self.asked_at.lock().expect("время") = None;
        }
    }

    /// Ключ узла задан и узел в реестре — раз на новой высоте попробовать ответить на проверку.
    fn prove_storage(&self) {
        let Some(k) = self.node_key.lock().expect("ключ узла").clone() else { return };
        let k = &k;
        let mut c = self.chain.lock().expect("цепь");
        let h = c.height();
        if self.proved_at.swap(h, Ordering::Relaxed) == h {
            return;
        }
        let Some(t) = c.storage_proof(k) else { return };
        let epoch = (c.regular() + 1) / self.p.node_epoch;
        match c.add_tx(t.clone()) {
            Ok(_) => {
                drop(c);
                log(&format!("ответ на проверку хранения эпохи {epoch} отправлен"));
                self.broadcast(&Msg::Tx(Tx::Node(t).encode()), None);
            }
            Err(nxc_chain::TxError::Mempool(_)) => {} // уже ждёт в мемпуле
            Err(e) => log(&format!("ответ на проверку хранения не принят: {e:?}")),
        }
    }

    /// Без плана: если у кого-то цепь тяжелее или выше нашей — попросить у самого тяжёлого хеши.
    fn ask_heaviest(&self, peers: &[(u64, Arc<Peer>)], out: &mut Vec<(Arc<Peer>, Msg)>) {
        let (our_h, our_w) = {
            let c = self.chain.lock().expect("цепь");
            (c.height(), c.work(&c.tip()).unwrap_or(0))
        };
        let best = peers
            .iter()
            .map(|(_, p)| (*p.work.lock().expect("вес"), p.height.load(Ordering::Relaxed), p))
            .filter(|(w, h, _)| *w > our_w || *h > our_h)
            .max_by_key(|(w, h, _)| (*w, *h));
        let Some((_, h, p)) = best else { return };
        let mut at = self.asked_at.lock().expect("время");
        if at.is_some_and(|t| t.elapsed() < self.stall()) {
            return;
        }
        *at = Some(Instant::now());
        log(&format!("у пира {} высота {h}, у нас {our_h} — прошу хеши", p.addr));
        out.push(((*p).clone(), self.locator()));
    }

    /// Не больше `market_wallets_per_ip` разных кошельков на рынке с одного IP. Считаются только
    /// кошельки, подключённые прямо к узлу; пересланное другими узлами — нет (у них свой учёт).
    /// Поэтому это правило узла, не сети: обойти можно своим узлом или VPN.
    fn market_ip_ok(&self, addr: &str, who: [u8; 32]) -> bool {
        let Ok(sa) = addr.parse::<std::net::SocketAddr>() else { return true };
        let mut m = self.market_ips.lock().expect("рынок");
        let set = m.entry(sa.ip()).or_default();
        set.contains(&who) || {
            let ok = (set.len() as u64) < self.p.market_wallets_per_ip;
            if ok {
                set.insert(who);
            }
            ok
        }
    }

    fn handle(self: &Arc<Self>, stream: TcpStream) {
        let addr = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
        let Ok(writer) = stream.try_clone() else { return };
        let _ = stream.set_nodelay(true);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let peer = Arc::new(Peer {
            addr: addr.clone(),
            writer: Mutex::new(writer),
            height: AtomicU64::new(0),
            work: Mutex::new(0),
            agrees_to: AtomicU64::new(0),
            is_node: std::sync::atomic::AtomicBool::new(false),
        });
        self.peers.lock().expect("пиры").insert(id, peer.clone());
        log(&format!("подключён пир {addr}"));
        peer.send(&self.hello());
        peer.send(&Msg::Ping(unix_ms() as u64));

        let mut reader = BufReader::new(stream);
        let mut limit = RateLimit::new(&self.p, self.started.elapsed().as_millis() as u64);
        let reason = loop {
            let msg = match Msg::read(&mut reader, self.max_frame()) {
                Ok(m) => m,
                Err(e) => break format!("соединение закрыто: {e}"),
            };
            if !matches!(msg, Msg::Block(_)) && limit.on_message(&self.p, self.started.elapsed().as_millis() as u64) == Verdict::Ban {
                break "слишком много сообщений — бан".into();
            }
            match msg {
                Msg::Hello { chain_id, protocol, height, work, .. } => {
                    if chain_id != self.p.chain_id {
                        break "другая сеть".into();
                    }
                    // Новее нас — не помеха (J-136): подходим ли ему мы, он решит сам.
                    if protocol < MIN_PROTOCOL {
                        break format!("слишком старая программа: версия общения {protocol}, нужна от {MIN_PROTOCOL}");
                    }
                    peer.height.store(height, Ordering::Relaxed);
                    let first = !peer.is_node.swap(true, Ordering::Relaxed);
                    *peer.work.lock().expect("вес") = work;
                    // Новому узлу — наша очередь транзакций (J-086): иначе он не узнает о том,
                    // что прислали до его подключения (переводы, предложения рынка).
                    if first {
                        // Обмен адресами (J-116): «я слушаю порт …» и «пришли известные адреса».
                        if let Some(port) = self.net.port {
                            peer.send(&Msg::Listen { port, id: self.net.id });
                        }
                        peer.send(&Msg::GetAddrs);
                        let txs: Vec<Vec<u8>> = self.chain.lock().expect("цепь").mempool.by_priority().map(|(_, t)| t.encode()).collect();
                        for t in txs {
                            peer.send(&Msg::Tx(t));
                        }
                        let notes = self.chats.lock().expect("чаты").recent((unix_ms() / 1_000) as u64, self.p.max_block_bytes as usize / 4);
                        if !notes.is_empty() {
                            peer.send(&Msg::ChatPut(notes));
                        }
                        let requests = self.requests.lock().expect("запросы").all(self.p.max_block_bytes as usize / 4);
                        if !requests.is_empty() {
                            peer.send(&Msg::MultiPut(requests));
                        }
                        let joins: Vec<Vec<u8>> = self.requests.lock().expect("запросы").joins(|_| true).iter().map(|j| j.encode()).collect();
                        if !joins.is_empty() {
                            peer.send(&Msg::JoinPut(joins));
                        }
                    }
                }
                Msg::Locator(loc) => peer.send(&self.hashes_after(&loc)),
                Msg::Hashes { start, hashes } => {
                    if hashes.len() as u64 > self.p.sync_hashes_per_reply {
                        break "слишком длинный список хешей".into();
                    }
                    self.on_hashes(id, &peer, start, hashes);
                }
                Msg::GetBlocks { from, count } => {
                    let blocks: Vec<Vec<u8>> = {
                        let c = self.chain.lock().expect("цепь");
                        (from..from + u64::from(count).min(self.p.sync_range_blocks))
                            .map_while(|h| c.block_at(h).filter(|b| !b.txs.is_empty()).map(Block::encode))
                            .collect()
                    };
                    let mut w = peer.writer.lock().expect("запись");
                    for b in blocks {
                        if Msg::Block(b).write(&mut *w).is_err() {
                            break;
                        }
                    }
                }
                Msg::Block(bytes) => {
                    if let Err(e) = self.on_block(bytes, Some((id, &peer))) {
                        break e;
                    }
                }
                Msg::Tx(bytes) => {
                    let reply = match Tx::decode(&bytes, self.p.max_memo_bytes as usize) {
                        Ok(Tx::Coinbase { .. }) => Err("coinbase нельзя прислать".into()),
                        Ok(Tx::Node(n)) if matches!(n.op, nxc_chain::NodeOp::OfferOpen { .. } | nxc_chain::NodeOp::OfferTake { .. }) && !peer.is_node.load(Ordering::Relaxed) && !self.market_ip_ok(&addr, n.from) => {
                            Err(format!("с одного IP на рынке не больше {} кошельков", self.p.market_wallets_per_ip))
                        }
                        Ok(t) => self.chain.lock().expect("цепь").add_tx(t).map(|_| ()).map_err(|e| format!("{e:?}")),
                        Err(e) => Err(format!("неразборчиво: {e:?}")),
                    };
                    if reply.is_ok() {
                        log(&format!("транзакция от {addr} принята в очередь — пересылаю пирам"));
                        self.broadcast(&Msg::Tx(bytes), Some(id));
                    }
                    // Ответ нужен кошельку; узлу, приславшему из своей очереди, — нет (уже есть — не ошибка).
                    if !peer.is_node.load(Ordering::Relaxed) {
                        peer.send(&Msg::TxReply(reply.err().unwrap_or_default()));
                    }
                }
                Msg::SyncPut { mailbox, data } => {
                    if data.len() as u64 > self.p.devsync_item_bytes {
                        break "слишком длинное сообщение синхронизации".into();
                    }
                    let ttl = std::time::Duration::from_secs(self.p.devsync_ttl_secs);
                    let mut m = self.mailboxes.lock().expect("ящики");
                    m.retain(|_, v| {
                        v.retain(|(t, _)| t.elapsed() < ttl);
                        !v.is_empty()
                    });
                    // Новую записку пересылаем пирам: устройства обычно говорят каждое со своим узлом.
                    // Уже известная не пересылается — так рассылка не ходит по кругу.
                    let fresh = (m.contains_key(&mailbox) || (m.len() as u64) < self.p.devsync_boxes) && {
                        let v = m.entry(mailbox).or_default();
                        let fresh = !v.iter().any(|(_, d)| *d == data);
                        if fresh {
                            v.push((Instant::now(), data.clone()));
                            let extra = v.len().saturating_sub(self.p.devsync_box_items as usize);
                            v.drain(..extra);
                        }
                        fresh
                    };
                    drop(m);
                    if fresh {
                        self.broadcast(&Msg::SyncPut { mailbox, data }, Some(id));
                    }
                }
                Msg::SyncGet { mailbox } => {
                    let ttl = std::time::Duration::from_secs(self.p.devsync_ttl_secs);
                    let items = self.mailboxes.lock().expect("ящики").get(&mailbox).map(|v| v.iter().filter(|(t, _)| t.elapsed() < ttl).map(|(_, d)| d.clone()).collect()).unwrap_or_default();
                    peer.send(&Msg::SyncBox { you: addr.clone(), items });
                }
                Msg::ChatPut(items) | Msg::Chat(items) => {
                    if self.on_chat(&items, id).is_err() {
                        break "поддельная подпись в чате".into();
                    }
                }
                Msg::MultiPut(items) => {
                    if self.on_requests(&items, id).is_err() {
                        break "поддельная подпись в запросе".into();
                    }
                }
                Msg::MultiGet { key } => {
                    let c = self.chain.lock().expect("цепь");
                    let items = self.requests.lock().expect("запросы").of(&key, |v| c.state.vault(v).is_some_and(|v| v.has(&key)));
                    drop(c);
                    peer.send(&Msg::MultiList(items));
                }
                Msg::JoinPut(items) => {
                    if self.on_joins(&items, id).is_err() {
                        break "поддельная подпись в заявке".into();
                    }
                }
                Msg::VaultGet { key } => peer.send(&Msg::Vaults(self.vaults_of(&key))),
                Msg::GetSupply => {
                    let m = {
                        let c = self.chain.lock().expect("цепь");
                        Msg::Supply { height: c.height(), circulating: c.state.globals.circulating, burned: c.state.globals.burned_total }
                    };
                    peer.send(&m);
                }
                Msg::LockGet { key } => peer.send(&Msg::Locks(self.locks_of(&key))),
                Msg::ChatGet { offer } => {
                    let (items, ask) = {
                        let mut c = self.chats.lock().expect("чаты");
                        // Кошелёк открыл чат — заодно спросить другие узлы: ответ увидит следующее чтение.
                        let ask = !peer.is_node.load(Ordering::Relaxed) && c.should_ask(offer, (unix_ms() / 1_000) as u64);
                        (c.of(&offer), ask)
                    };
                    peer.send(&Msg::Chat(items));
                    if ask {
                        let nodes: Vec<Arc<Peer>> = self.peers.lock().expect("пиры").values().filter(|p| p.is_node.load(Ordering::Relaxed)).cloned().collect();
                        for n in nodes {
                            n.send(&Msg::ChatGet { offer });
                        }
                    }
                }
                Msg::GetAccount { key, amount } => {
                    let m = {
                        let c = self.chain.lock().expect("цепь");
                        let a = c.state.account(&key);
                        Msg::Account {
                            balance: a.balance,
                            nonce: c.next_nonce(&key),
                            fee: c.suggested_fee(amount, 0),
                            height: c.height(),
                            maturing: c.state.maturing_for(&key),
                            // Счёт созревания — по обычным блокам, человеку показываем высоту (J-144).
                            unlock: c.state.next_unlock_for(&key).map_or(0, |n| c.height_of(n)),
                            light_fee: if self.p.light_blocks { c.light_fee(&key, amount, self.now()) } else { 0 },
                            confirmed: a.nonce,
                        }
                    };
                    peer.send(&m);
                }
                // Заготовка лёгкого блока перевода (SPEC 3.7, проект, J-065): метка — не раньше
                // `light_gap_secs` после вершины; пустой блок в ответе — «переводов для лёгкого блока нет».
                Msg::GetTemplate { algo: nxc_chain::LIGHT_ALGO, .. } => {
                    let block = {
                        let mut c = self.chain.lock().expect("цепь");
                        let ts = self.now().max(c.tip_header().timestamp + self.p.light_gap_secs);
                        c.light_template(ts)
                    };
                    peer.send(&Msg::Template { seed: [0; 32], block: block.map(|b| b.encode()).unwrap_or_default() });
                }
                Msg::GetTemplate { miner, algo } => {
                    let want = match algo {
                        0 => Some(Algo::RandomX),
                        1 => Some(Algo::KawPow),
                        _ => None,
                    };
                    let (block, seed, _) = self.template(miner, want);
                    peer.send(&Msg::Template { seed, block: block.encode() });
                }
                Msg::Account { .. } | Msg::TxReply(_) | Msg::Template { .. } | Msg::SyncBox { .. } | Msg::Offers(_) | Msg::History(_) | Msg::MultiList(_) | Msg::Vaults(_) | Msg::Locks(_) | Msg::Supply { .. } => {}
                // История счёта для кошелька (J-093): узел только находит транзакции, разбирает их кошелёк.
                Msg::GetHistory { key, before, limit } => {
                    let items = {
                        let c = self.chain.lock().expect("цепь");
                        c.history(&key, before, usize::from(limit).min(nxc_p2p::proto::MAX_HISTORY))
                            .into_iter()
                            .map(|(h, ts, t)| [&h.to_le_bytes()[..], &ts.to_le_bytes(), &t.encode()].concat())
                            .collect()
                    };
                    peer.send(&Msg::History(items));
                }
                Msg::Listen { port, id } => {
                    if id == self.net.id {
                        self.net.mark_own(&addr);
                        break "соединение с самим собой".into();
                    }
                    if let Some((ip, _)) = addr.rsplit_once(':') {
                        self.net.learn(&self.p, &format!("{ip}:{port}"), true);
                    }
                }
                Msg::GetAddrs => peer.send(&Msg::Addrs(self.net.sample(nxc_p2p::proto::MAX_ADDRS))),
                Msg::Addrs(list) => {
                    for a in list {
                        self.net.learn(&self.p, &a, false);
                    }
                }
                Msg::GetOffers => {
                    // Предложения из блоков и ещё ждущие блока (в мемпуле): у ждущих срок 0 — так
                    // кошелёк показывает «ждёт блока», а принять их пока нельзя.
                    let items = {
                        let c = self.chain.lock().expect("цепь");
                        let mut v: Vec<Vec<u8>> = c.state.offers().map(|(id, o)| [&id[..], &nxc_state::Offer { expires: c.height_of(o.expires), ..o.clone() }.bytes()].concat()).collect();
                        for (_, t) in c.mempool.by_priority() {
                            if let Tx::Node(n) = t
                                && let nxc_chain::NodeOp::OfferOpen { kind, amount, text } = &n.op
                            {
                                let o = nxc_state::Offer { owner: n.from, kind: *kind, amount: *amount, bond: self.p.market_bond, text: text.clone(), taker: None, expires: 0, vote_owner: None, vote_taker: None };
                                v.push([&n.offer_id()[..], &o.bytes()].concat());
                            }
                        }
                        v
                    };
                    peer.send(&Msg::Offers(items));
                }
                Msg::Unknown(kind) => peer.send(&Msg::Unsupported(kind)),
                Msg::Unsupported(_) => {}
                Msg::Ping(n) => peer.send(&Msg::Pong(n)),
                Msg::Pong(sent) => log(&format!("задержка до {addr}: {} мс туда-обратно", (unix_ms() as u64).saturating_sub(sent))),
            }
        };
        self.peers.lock().expect("пиры").remove(&id);
        log(&format!("пир {} отключён: {reason}", peer.addr));
    }

    /// Шаблон блока на вершине: (блок, ключ RandomX, вершина). Его же получают внешние майнеры.
    /// `want` — алгоритм, который нужен майнеру: если очередь чужая, а с родителя прошло
    /// `fallback_after` (запасной выход, SPEC 3.2), дать шаблон его алгоритма.
    fn template(&self, miner: [u8; 32], want: Option<Algo>) -> (Block, [u8; 32], [u8; 32]) {
        let mut c = self.chain.lock().expect("цепь");
        let parent = c.tip_header().timestamp;
        let mut ts = if self.dev_clock { parent + self.p.block_time_secs } else { self.now().max(parent + 1) };
        let mut algo = Algo::assigned(c.regular() + 1);
        let opens = c.regular_time() + self.p.fallback_after;
        if let Some(w) = want
            && w != algo
            && self.now() >= opens
        {
            algo = w;
            ts = ts.max(opens);
        }
        let tip = c.tip();
        let seed = c.rx_seed(&tip, c.height() + 1);
        (c.template(miner, ts, algo), seed, tip)
    }

    /// Майнинг. В сетях с проверкой работы — настоящая работа: RandomX (J-041) и KawPoW
    /// (J-042, проверочный код на процессоре — медленно, для тестовых сетей).
    fn mine(self: &Arc<Self>, every: Duration, miner: [u8; 32]) {
        let pows = self.p.check_pow.then(Pows::default);
        'blocks: loop {
            std::thread::sleep(every);
            let (mut block, seed, tip) = self.template(miner, None);
            if let Some(pows) = &pows {
                let started = Instant::now();
                let mut tries = 0u64;
                loop {
                    let found = if block.header.algo == 0 { pows.rx.mine(&block.header, &seed, 16) } else { pows.kp.mine(&block.header, 16) };
                    if let Some(found) = found {
                        block.header = found;
                        break;
                    }
                    tries += 16;
                    block.header.nonce = block.header.nonce.wrapping_add(16);
                    if self.chain.lock().expect("цепь").tip() != tip {
                        continue 'blocks; // кто-то нашёл блок раньше — начинаем на новой вершине
                    }
                }
                let name = if block.header.algo == 0 { "RandomX" } else { "KawPoW" };
                let ms = started.elapsed().as_millis().max(1);
                log(&format!("найден блок {name}: {tries} хешей за {ms} мс ({} хеш/с)", u128::from(tries) * 1_000 / ms));
            }
            if let Err(e) = self.on_block(block.encode(), None) {
                log(&format!("свой блок не прошёл: {e}"));
            }
        }
    }
}

fn connect(target: &str, socks: Option<&str>) -> std::io::Result<TcpStream> {
    match socks {
        Some(proxy) => {
            let (host, port) = target.rsplit_once(':').ok_or_else(|| std::io::Error::other("адрес без порта"))?;
            socks5_connect(proxy, host, port.parse().map_err(|_| std::io::Error::other("плохой порт"))?)
        }
        None => TcpStream::connect(target),
    }
}

/// Ответ на команду окна (режим `--app`).
fn app_reply(node: &Node, r: &nxc_p2p::app::Request) -> Option<nxc_p2p::app::Reply> {
    use nxc_p2p::app::{Reply, hex};
    if let Some(x) = service::reply(node, r) {
        return Some(x);
    }
    let peers: Vec<Arc<Peer>> = node.peers.lock().expect("пиры").values().cloned().collect();
    Some(match r.cmd.as_str() {
        "status" => {
            let syncing = node.sync.lock().expect("план").is_some();
            let c = node.chain.lock().expect("цепь");
            let best = peers.iter().map(|p| p.height.load(Ordering::Relaxed)).max().unwrap_or(0);
            let (warn, at) = match c.update_warning() {
                None => ("", 0),
                Some(nxc_chain::chain::UpdateWarning::Voting) => ("voting", 0),
                Some(nxc_chain::chain::UpdateWarning::LockedIn { active_at }) => ("locked_in", active_at),
            };
            Reply::ok()
                .str("network", node.p.name)
                .num("height", c.height())
                .str("tip", &hex(&c.tip()))
                .num("tip_time", c.tip_header().timestamp)
                .num("peers", peers.len() as u64)
                .num("best_peer_height", best)
                .bool("syncing", syncing || best > c.height())
                .num("difficulty_rx", c.difficulties_after(&c.tip())[0])
                .num("difficulty_kp", c.difficulties_after(&c.tip())[1])
                .num("mempool", c.mempool.len() as u64)
                .num("nodes", c.state.nodes().count() as u64)
                .num("uptime", node.started.elapsed().as_secs())
                // Сеть переходит на обновление, которого нет в этой программе (SPEC 12.5).
                .str("update", warn)
                .num("update_at", at)
        }
        // Голосование майнеров (SPEC 12, J-135): предложения, голоса текущего окна и голос этого узла.
        "votes" => {
            use nxc_consensus::versionbits::DeploymentState as D;
            let c = node.chain.lock().expect("цепь");
            let (next, w) = (c.height() + 1, node.p.vote_window);
            let window = next / w;
            let items: Vec<String> = node.p.deployments.iter().map(|d| {
                let (yes, blocks) = c.window_votes(window, d.bit);
                let state = c.deployment_state(d, next);
                let (name, at) = match state {
                    D::Defined => ("defined", d.start_height.div_ceil(w) * w),
                    D::Started => ("started", d.timeout_height),
                    D::LockedIn { since_window } => ("locked_in", (since_window + node.p.vote_lock_in_windows) * w),
                    D::Active => ("active", 0),
                    D::Failed => ("failed", 0),
                };
                // `at`: начало голосования, крайний срок или включение — по состоянию.
                Reply::ok().str("name", d.name).str("state", name).num("at", at).num("yes", yes).num("blocks", blocks)
                    .num("percent", (yes * 100).checked_div(blocks).unwrap_or(0)).bool("vote", !c.vote_no.contains(d.name)).object()
            }).collect();
            Reply::ok().raw("items", format!("[{}]", items.join(","))).num("height", c.height()).num("window_end", (window + 1) * w)
                .num("need_percent", node.p.vote_threshold * 100 / w).num("block_time_secs", node.p.block_time_secs)
        }
        "vote" => {
            let (name, yes) = (r.arg(0)?, r.arg(1)?);
            if !node.p.deployments.iter().any(|d| d.name == name) || !matches!(yes, "yes" | "no") {
                return Some(Reply::err("bad_vote", "vote <название> yes|no"));
            }
            let mut c = node.chain.lock().expect("цепь");
            if yes == "yes" { c.vote_no.remove(name); } else { c.vote_no.insert(name.into()); }
            let list: String = c.vote_no.iter().map(|n| format!("{n}\n")).collect();
            drop(c);
            if let Some(f) = node.watch.lock().expect("слежка").file("vote_no")
                && let Err(e) = std::fs::write(f, list)
            {
                return Some(Reply::err("not_saved", &format!("голос действует до перезапуска узла: {e}")));
            }
            log(&format!("голос за «{name}»: {yes}"));
            Reply::ok()
        }
        "peers" => {
            let list: Vec<String> = peers
                .iter()
                .map(|p| Reply::ok().str("addr", &p.addr).num("height", p.height.load(Ordering::Relaxed)).bool("checked", p.agrees_to.load(Ordering::Relaxed) > 0).object())
                .collect();
            Reply::ok().raw("peers", format!("[{}]", list.join(",")))
        }
        "nodes" => {
            let c = node.chain.lock().expect("цепь");
            let epoch = (c.regular() + 1) / node.p.node_epoch;
            let (mut total, mut proved, mut paid, mut free) = (0u64, 0u64, 0u64, 0u64);
            for (k, e) in c.state.nodes() {
                total += 1;
                free += u64::from(e.bond == 0);
                proved += u64::from(c.state.is_proved(k));
                paid += u64::from(e.registered_epoch < epoch);
            }
            // `bond` — залог для регистрации сейчас (SPEC 4.2), `epoch_blocks` — длина эпохи выплат (J-106).
            let bond = c.next_bond();
            Reply::ok().num("nodes", total).num("paid_this_epoch", paid).num("proved_this_epoch", proved).num("epoch", epoch)
                .num("bond", bond).str("bond_nxc", &nxc_consensus::amount::format_atoms(bond)).num("epoch_blocks", node.p.node_epoch)
                // Бесплатные узлы (J-118): сколько их и какая доля пула им идёт, % (остальное — узлам с залогом).
                .num("free", free).num("free_share", node.p.node_free_share_percent).num("bond_share", 100u64.saturating_sub(node.p.node_free_share_percent))
        }
        // Включить / выключить ответы на проверки ключом кошелька без перезапуска (J-120).
        "node_key" => {
            let hex = r.arg(0)?;
            let bytes: Vec<u8> = (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()).collect();
            let Ok(secret) = <[u8; 32]>::try_from(bytes.as_slice()) else {
                return Some(Reply::err("bad_key", "ключ — 64 шестнадцатеричных знака"));
            };
            let k = nxc_crypto::Keypair::from_secret(&secret);
            let addr = nxc_crypto::wallet_keys::address(&k.public()).to_uppercase();
            log(&format!("ключ узла задан: {addr}"));
            *node.node_key.lock().expect("ключ узла") = Some(k);
            node.proved_at.store(u64::MAX, Ordering::Relaxed);
            Reply::ok().str("node_key", &addr)
        }
        "node_key_off" => {
            *node.node_key.lock().expect("ключ узла") = None;
            log("ключ узла убран: на проверки не отвечаю");
            Reply::ok()
        }
        // `node_status [адрес]` (J-120): состояние узла этого адреса (или ключа узла): оформляется
        // (ждёт блока), оформлен и с какого блока начнёт получать, отвечает ли сейчас.
        "node_status" => {
            let own = node.node_key.lock().expect("ключ узла").as_ref().map(nxc_crypto::Keypair::public);
            let asked = r.arg(0).and_then(nxc_crypto::wallet_keys::parse_address);
            let Some(key) = asked.or(own) else {
                return Some(Reply::ok().bool("has_key", false));
            };
            let c = node.chain.lock().expect("цепь");
            let height = c.height();
            let pending = c.mempool.by_priority().any(|(_, t)| matches!(t, Tx::Node(n) if n.from == key && matches!(n.op, nxc_chain::NodeOp::Register { .. } | nxc_chain::NodeOp::RegisterFree { .. })));
            let r = Reply::ok()
                .bool("has_key", own == Some(key))
                .bool("key_set", own.is_some())
                .str("node_key", &nxc_crypto::wallet_keys::address(&key).to_uppercase())
                .num("height", height)
                .num("block_time_secs", node.p.block_time_secs)
                .bool("pending", pending);
            match c.state.node(&key) {
                None => r.bool("registered", false),
                Some(e) => r
                    .num("eligible_from", c.height_of((e.registered_epoch + 1) * node.p.node_epoch))
                    .num("call", c.node_call((c.regular() + 1) / node.p.node_epoch, &key).map_or(0, |n| c.height_of(n)))
                    .bool("registered", true)
                    .num("bond", e.bond)
                    .str("bond_nxc", &nxc_consensus::amount::format_atoms(e.bond))
                    .bool("free", e.bond == 0)
                    .num("registered_epoch", e.registered_epoch)
                    .num("missed", e.missed)
                    .bool("proved_this_epoch", c.state.is_proved(&key))
                    .str("payout", &nxc_crypto::wallet_keys::address(&e.payout).to_uppercase()),
            }
        }
        _ => return None,
    })
}

/// Список первого блока из файлов шлюза (J-162): подарки (SPEC 3.8) — «адрес …», розыгрыш (SPEC 3.9) —
/// «адрес, записано, место, приз». Тот же список `scripts/launch_copy.sh` вписывает в программы для людей.
fn launch_lists(gifts: &str, raffle: &str) -> Result<Vec<([u8; 32], u64)>, String> {
    use nxc_consensus::params::{LAUNCH_GIFT, LAUNCH_GIFT_MAX, RAFFLE_PRIZES};
    let rows = |t: &str| t.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split_whitespace().map(String::from).collect::<Vec<_>>()).collect::<Vec<_>>();
    let key = |a: &str| nxc_crypto::wallet_keys::parse_address(a).ok_or(format!("это не адрес: {a}"));
    let mut sum = std::collections::BTreeMap::<[u8; 32], u64>::new();
    for r in rows(gifts) {
        if sum.insert(key(&r[0])?, LAUNCH_GIFT).is_some() {
            return Err(format!("подарок записан дважды: {}", r[0]));
        }
    }
    if sum.len() > LAUNCH_GIFT_MAX {
        return Err("подарков больше, чем мест".into());
    }
    let rows = rows(raffle);
    let mut won = Vec::new();
    for r in &rows {
        let n = |i: usize| r.get(i).and_then(|v| v.parse::<u64>().ok()).ok_or(format!("непонятная строка: {}", r.join(" ")));
        if n(2)? > 0 {
            won.push((n(2)?, n(3)?));
            *sum.entry(key(&r[0])?).or_default() += n(3)?;
        }
    }
    won.sort_unstable();
    if won != (1..).zip(RAFFLE_PRIZES).take(rows.len()).collect::<Vec<_>>() {
        return Err("неверные места или призы".into());
    }
    Ok(sum.into_iter().collect())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let has = |name: &str| args.iter().any(|a| a == name);
    APP.store(has("--app"), Ordering::Relaxed);
    let p = match get("--net").as_deref() {
        Some("mainnet") => MAINNET.clone(),
        Some("testnet") => TESTNET.clone(),
        _ => REGTEST.clone(),
    };
    let mut p = p;
    if has("--pow") {
        if p.name != "regtest" {
            eprintln!("--pow только для regtest: в testnet и mainnet проверка работы включена всегда");
            std::process::exit(2);
        }
        p.check_pow = true;
        p.initial_difficulty = [nxc_consensus::params::REGTEST_POW_DIFFICULTY; 2];
    }
    let dev_clock = has("--dev-clock");
    if p.name == "mainnet" && (has("--mine") || dev_clock) {
        eprintln!("--mine и --dev-clock только для тестовых сетей: в mainnet блоки ищет майнер (PoW)");
        std::process::exit(2);
    }
    if (has("--test-funds") || has("--fill-blocks")) && p.name != "regtest" {
        eprintln!("--test-funds и --fill-blocks только для regtest");
        std::process::exit(2);
    }
    if let Some(gifts) = get("--launch-lists") {
        let raffle = args.iter().position(|a| a == "--launch-lists").and_then(|i| args.get(i + 2)).cloned().unwrap_or_default();
        let read = |f: &str| std::fs::read_to_string(f).unwrap_or_else(|e| {
            eprintln!("{f}: {e}");
            std::process::exit(2)
        });
        let list = launch_lists(&read(&gifts), &read(&raffle)).unwrap_or_else(|e| {
            eprintln!("--launch-lists: {e}");
            std::process::exit(2)
        });
        log(&format!("подарки и призы первого блока: {} адресов, {} NXC", list.len(), list.iter().map(|x| x.1).sum::<u64>() / nxc_consensus::COIN));
        p.launch_gifts = Vec::leak(list);
    }
    let p_for_key = p.clone();
    let node = Arc::new(Node {
        chain: Mutex::new(Chain::new(p.clone(), p.genesis_time)),
        p,
        peers: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(0),
        dev_clock,
        started: Instant::now(),
        store: Mutex::new(None),
        sync: Mutex::new(None),
        asked_at: Mutex::new(None),
        node_key: Mutex::new(get("--node-key").map(|f| {
            let (words, _) = nxc_wallet::read_words(&f).unwrap_or_else(|e| panic!("{e}"));
            let w = nxc_wallet::Wallet::from_words(&p_for_key, &words, "", 0, 0).unwrap_or_else(|e| panic!("слова в {f}: {e:?}"));
            log(&format!("ключ узла: {}", w.address.to_uppercase()));
            w.keypair().clone()
        })),
        proved_at: AtomicU64::new(u64::MAX),
        watch: Mutex::new(service::Watch::new(get("--data").map(std::path::PathBuf::from))),
        mailboxes: Mutex::new(HashMap::new()),
        chats: Mutex::new(chat::Chats::default()),
        requests: Mutex::default(),
        market_ips: Mutex::new(HashMap::new()),
        net: discovery::Net::new(get("--listen").and_then(|l| l.rsplit_once(':').and_then(|(_, p)| p.parse().ok())), get("--data").map(|d| std::path::PathBuf::from(d).join("peers.txt"))),
    });
    if node.p.check_pow {
        // Сеть с проверкой работы: без неё узел принимал бы блоки без труда майнеров.
        node.chain.lock().expect("цепь").set_pow(Box::new(Pows::default()));
    }
    if has("--test-funds") {
        fill::fund(&mut node.chain.lock().expect("цепь"), &node.p);
    }
    if let Some(dir) = get("--data") {
        let mut c = node.chain.lock().expect("цепь");
        let fresh = std::mem::replace(&mut *c, Chain::new(node.p.clone(), node.p.genesis_time));
        let pow = fresh.has_pow();
        let (st, mut chain) = store::Store::open(&dir, fresh, node.p.genesis_time, log).unwrap_or_else(|e| {
            eprintln!("не открыть цепь в {dir}: {e}");
            std::process::exit(2)
        });
        if pow {
            chain.set_pow(Box::new(Pows::default()));
        }
        chain.vote_no = std::fs::read_to_string(std::path::Path::new(&dir).join("vote_no")).unwrap_or_default().lines().map(String::from).collect();
        log(&format!("с диска: высота {}, {} КБ на диске, {} мс", chain.height(), st.bytes() / 1_000, node.started.elapsed().as_millis()));
        *c = chain;
        drop(c);
        *node.store.lock().expect("диск") = Some(st);
        *node.chats.lock().expect("чаты") = chat::Chats::open(&node.p, Some(std::path::PathBuf::from(&dir).join("chats.dat")), (unix_ms() / 1_000) as u64);
        *node.requests.lock().expect("запросы") = multi::Requests::open(&node.p, std::path::PathBuf::from(&dir).join("multi.dat"), (unix_ms() / 1_000) as u64);
    }
    log(&format!("узел Cynix, сеть {}", node.p.name));
    let fill_n = get("--fill-blocks").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    for round in 0..fill_n {
        let bytes = {
            let mut c = node.chain.lock().expect("цепь");
            fill::fill_mempool(&mut c, &node.p, round);
            let ts = c.tip_header().timestamp + node.p.block_time_secs;
            let algo = Algo::assigned(c.regular() + 1);
            c.template(hash(b"fill"), ts, algo).encode()
        };
        log(&format!("полный блок {}: {} КБ", round + 1, bytes.len() / 1_000));
        if let Err(e) = node.on_block(bytes, None) {
            log(&format!("полный блок не прошёл: {e}"));
        }
    }

    if let Some(addr) = get("--listen") {
        let listener = TcpListener::bind(&addr).unwrap_or_else(|e| panic!("не открыть {addr}: {e}"));
        log(&format!("слушаю {addr}"));
        let n = node.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                // Соединений не больше `max_connections` (J-116): лишние входящие закрываем сразу.
                if n.peers.lock().expect("пиры").len() as u64 >= n.p.max_connections {
                    continue;
                }
                let n = n.clone();
                std::thread::spawn(move || n.handle(s));
            }
        });
    }
    let socks = get("--socks");
    // Пиры: заданные `--peer`; если их нет — адреса из параметров сети (J-055).
    // `--no-seeds` — для самого узла из списка (иначе он подключался бы к себе).
    let mut targets: Vec<String> = args.iter().enumerate().filter(|(_, a)| *a == "--peer").filter_map(|(i, _)| args.get(i + 1).cloned()).collect();
    if targets.is_empty() && !has("--no-seeds") {
        targets = node.p.seed_peers.iter().map(|s| (*s).to_string()).collect();
    }
    for target in targets {
        node.net.dialing(&target);
        let (n, socks) = (node.clone(), socks.clone());
        std::thread::spawn(move || loop {
            match connect(&target, socks.as_deref()) {
                Ok(s) => n.handle(s),
                Err(e) => log(&format!("не подключиться к {target}: {e}")),
            }
            std::thread::sleep(Duration::from_secs(3));
        });
    }
    {
        let n = node.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(50));
            n.tick();
        });
    }
    {
        let n = node.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(5));
            let live: HashSet<Hash> = n.chain.lock().expect("цепь").state.offers().map(|(id, _)| *id).collect();
            n.chats.lock().expect("чаты").sweep(&n.p, (unix_ms() / 1_000) as u64, |o| live.contains(o));
            let c = n.chain.lock().expect("цепь");
            n.requests.lock().expect("запросы").sweep(&n.p, (unix_ms() / 1_000) as u64, |t| c.request_open(t), |j| c.state.vault(&j.vault).is_some_and(|v| !v.has(&j.key)));
        });
    }
    // Поиск пиров (J-116): исходящие из адресной книги до `outbound_peers` и поиск в локальной сети.
    if socks.is_none() {
        discovery::start(node.clone());
    }
    if has("--mine") {
        let every = Duration::from_millis(get("--mine-every-ms").and_then(|v| v.parse().ok()).unwrap_or(120_000));
        // Адрес кошелька (m1…) — награда ему; иначе имя превращается в ключ (только для тестов).
        let name = get("--miner").unwrap_or_else(|| "miner".into());
        let miner = nxc_crypto::wallet_keys::parse_address(&name).unwrap_or_else(|| hash(name.as_bytes()));
        let n = node.clone();
        std::thread::spawn(move || n.mine(every, miner));
    }

    // Команды окна — одинаковые для `--app` (через ввод) и для фоновой службы (`--control`, J-122).
    let command: service::Command = {
        let n = node.clone();
        Arc::new(move |r| {
            if r.cmd == "stop" {
                log("остановка по команде");
                // Сначала ответ окну, потом выход; блоки уже на диске — каждый пишется при приёме.
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(200));
                    std::process::exit(0);
                });
                return Some(nxc_p2p::app::Reply::ok());
            }
            app_reply(&n, r)
        })
    };
    service::start_watch(node.clone());
    if let Some(addr) = get("--control") {
        let dir = get("--data").map_or_else(|| std::path::PathBuf::from("."), std::path::PathBuf::from);
        let _ = std::fs::create_dir_all(&dir);
        service::control(&addr, dir.join("control.token"), command.clone());
    }
    if has("--app") {
        let stdin = std::io::stdin();
        let c = command.clone();
        nxc_p2p::app::serve(
            "nxc-node",
            &["status", "peers", "nodes", "node_status [адрес]", "node_key <секрет> — отвечать на проверки ключом кошелька (J-120)", "node_key_off", "watch <адрес> / unwatch <адрес>", "lang <код> — язык уведомлений (J-149)", "notify on|off|status — уведомления рабочего стола (J-122)", "votes — голосование майнеров (SPEC 12)", "vote <название> yes|no", "stop"],
            stdin.lock(),
            std::io::stdout(),
            |r| c(r),
        );
        return; // окно закрыло ввод — узел выходит
    }
    let exit_at = get("--exit-at-height").and_then(|v| v.parse::<u64>().ok());
    let quit_after = get("--quit-after-secs").and_then(|v| v.parse::<u64>().ok());
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let h = node.chain.lock().expect("цепь").height();
        if exit_at.is_some_and(|e| h >= e) {
            log(&format!("достигнута высота {h} за {} мс", node.started.elapsed().as_millis()));
            break;
        }
        if quit_after.is_some_and(|q| node.started.elapsed().as_secs() >= q) {
            log(&format!("время вышло, высота {h}"));
            break;
        }
    }
}

#[cfg(test)]
mod launch_tests {
    /// J-162: подарок и приз одного адреса складываются; повтор и неверный приз — отказ.
    #[test]
    fn lists_add_up_and_reject_errors() {
        let a = |i: u8| nxc_crypto::wallet_keys::address(&nxc_crypto::Keypair::from_secret(&[i; 32]).public()).to_uppercase();
        let coin = nxc_consensus::COIN;
        let raffle = format!("{} 5 1 {}\n{} 5 2 {}\n", a(1), 10_000 * coin, a(3), 5_000 * coin);
        let l = super::launch_lists(&format!("{} x\n{}\n", a(1), a(2)), &raffle).unwrap();
        let mut sums: Vec<_> = l.iter().map(|x| x.1 / coin).collect();
        sums.sort();
        assert_eq!(sums, [500, 5_000, 10_500]);
        assert!(super::launch_lists(&format!("{0}\n{0}\n", a(1)), "").is_err());
        assert!(super::launch_lists("", &raffle.replace(" 2 ", " 3 ")).is_err());
        assert!(super::launch_lists("мусор", "").is_err());
    }
}
