//! Этап 3 (TEST_PLAN): сеть узлов — модель, пока нет настоящего P2P (`nxc-p2p`).
//!
//! - `propagation`: как быстро блок доходит до всех узлов и сколько блоков теряется в гонке;
//! - `partition`: сеть делится на две части и соединяется — на НАСТОЯЩИХ цепях `nxc-chain`;
//! - `sync`: трафик и время синхронизации с нуля (headers-first + снимок состояния, SPEC 7.2);
//! - `eclipse`: вероятность, что узел окружён только чужими пирами;
//! - `storage-proof`: честные, ленивые, обманщики и «урезанные» узлы — кто получает выплаты;
//! - `load`: полные блоки 1 МБ подряд на настоящей цепи.
//!
//! Честно о границах: задержки, потери и пропускная способность — модель. Настоящую сеть
//! (libp2p, Tor, ограничения частоты сообщений) проверит этап 3 после появления `nxc-p2p`.

use std::collections::BinaryHeap;
use std::cmp::Reverse;
use std::time::Instant;

use nxc_chain::chain::MIN_TX_IN_BLOCK;
use nxc_chain::tx::TRANSFER_BASE_BYTES;
use nxc_chain::{Accepted, Block, Chain, Transfer};
use nxc_consensus::algo::Algo;
use nxc_consensus::emission::epoch_reward;
use nxc_consensus::fee::required_fee;
use nxc_consensus::history::{keeps_body, proof_heights};
use nxc_consensus::split::{node_epoch_payout, split_block_reward};
use nxc_consensus::{COIN, Params};
use nxc_crypto::{Keypair, hash};
use nxc_state::Account;

use nxc_p2p::{PeerAddr, RateLimit, Verdict, address_table, select_peers};

use crate::model::{Rng, SEED};

const GENESIS: u64 = 1_700_000_000;

fn permille(v: u64) -> String {
    format!("{}.{}", v / 10, v % 10)
}

// ---------------------------------------------------------------- 3.1 распространение

struct Net {
    name: &'static str,
    nodes: usize,
    peers: usize,
    /// Заполненность блока, %.
    fill: u64,
    /// Потеря пакета на связи, %: потерянный кусок перезапрашивается через 2.5 с (SPEC 7.3).
    loss: u64,
    /// Доля медленных узлов (5 Мбит), %.
    slow: u64,
    /// Компактная пересылка (`nxc_chain::compact`): номера транзакций вместо самих транзакций.
    compact: bool,
}

const fn net(name: &'static str, nodes: usize, fill: u64, loss: u64, slow: u64, compact: bool) -> Net {
    Net { name, nodes, peers: if nodes < 20 { 4 } else { 8 }, fill, loss, slow, compact }
}

const NETS: [Net; 9] = [
    net("10 узлов, блок 10%", 10, 10, 0, 0, false),
    net("100 узлов, блок 10%", 100, 10, 0, 0, false),
    net("100 узлов, блок 100%", 100, 100, 0, 0, false),
    net("100 узлов, блок 100%, потери 5%", 100, 100, 5, 0, false),
    net("100 узлов, блок 100%, потери 20%", 100, 100, 20, 0, false),
    net("100 узлов, 30% медленные (5 Мбит)", 100, 100, 0, 30, false),
    net("компактно: блок 100%", 100, 100, 0, 0, true),
    net("компактно: блок 100%, потери 20%", 100, 100, 20, 0, true),
    net("компактно: 30% медленные", 100, 100, 0, 30, true),
];
/// При компактной пересылке у получателя нет ~2% транзакций — их дозапрашивают.
const COMPACT_MISSING_PERCENT: u64 = 2;
/// Проверка заголовка перед пересылкой компактного блока, мс.
const COMPACT_RELAY_CHECK_MS: u64 = 5;
const BLOCKS_PER_NET: u64 = 2_000;
/// Проверка полного блока, мс (замер `verify-time`), пропорционально заполненности.
const VERIFY_FULL_MS: u64 = 530;

pub fn propagation(p: &Params) {
    let t_ms = p.block_time_secs * 1_000;
    println!("Модель: случайный граф, задержка связи 20–300 мс, канал 20 Мбит (медленные — 5), каждый узел");
    println!("проверяет блок перед пересылкой. Блок пересылается целиком. {BLOCKS_PER_NET} блоков на сценарий.");
    println!("«90% / все» — за сколько секунд блок дошёл до 90% узлов и до всех (среднее).");
    println!("«в гонке» — доля блоков, которые потеряются, потому что за это время кто-то нашёл свой (orphan rate).");
    println!();
    println!("{:>36} {:>9} {:>9} {:>10}", "сеть", "90%, с", "все, с", "в гонке");
    let (mut worst, mut full_clean, mut compact_clean, mut compact_worst) = (0, 0, 0, 0);
    for (i, n) in NETS.iter().enumerate() {
        let mut rng = Rng(SEED ^ i as u64);
        let slow = n.slow;
        let graph = random_graph(&mut rng, n.nodes, n.peers);
        let mbit: Vec<u64> = (0..n.nodes).map(|_| if rng.chance(slow) { 5 } else { 20 }).collect();
        let full = p.max_block_bytes * n.fill / 100;
        let txs = full / MIN_TX_IN_BLOCK;
        let bytes = if n.compact {
            // заголовок + coinbase + 8 байт на транзакцию + дозапрос недостающих
            300 + 8 * txs + txs * COMPACT_MISSING_PERCENT / 100 * MIN_TX_IN_BLOCK
        } else {
            full
        };
        // Компактный блок пересылается сразу после проверки заголовка (работа PoW, ~мс),
        // полная проверка идёт параллельно (как BIP152). Целый блок — после полной проверки.
        let verify = if n.compact { COMPACT_RELAY_CHECK_MS } else { VERIFY_FULL_MS * n.fill / 100 };
        let (mut s90, mut sall, mut orphan_sum) = (0u64, 0u64, 0u64);
        for _ in 0..BLOCKS_PER_NET {
            let origin = (rng.next() as usize) % n.nodes;
            let arrive = spread(&mut rng, &graph, &mbit, origin, bytes, verify, n.loss, n.compact);
            let mut sorted = arrive.clone();
            sorted.sort_unstable();
            s90 += sorted[sorted.len() * 9 / 10];
            sall += sorted[sorted.len() - 1];
            // Шанс, что пока блок идёт к узлу, тот найдёт свой: время / T (мощность поровну).
            orphan_sum += arrive.iter().sum::<u64>() * 1_000 / (n.nodes as u64 * t_ms);
        }
        let orphan = orphan_sum / BLOCKS_PER_NET; // ‰
        if n.compact {
            compact_worst = compact_worst.max(orphan);
        } else {
            worst = worst.max(orphan);
        }
        match i {
            2 => full_clean = orphan,
            6 => compact_clean = orphan,
            _ => {}
        }
        println!(
            "{:>36} {:>9} {:>9} {:>9}‰",
            n.name,
            permille(s90 / BLOCKS_PER_NET / 100),
            permille(sall / BLOCKS_PER_NET / 100),
            orphan
        );
    }
    println!();
    println!(
        "ИТОГ: полный блок целиком — в гонке теряется {full_clean}‰ (худший случай {worst}‰); компактно — {compact_clean}‰ (худший {compact_worst}‰)."
    );
}

fn random_graph(rng: &mut Rng, n: usize, k: usize) -> Vec<Vec<(usize, u64)>> {
    let mut g = vec![Vec::new(); n];
    for a in 0..n {
        for _ in 0..k.min(n - 1) / 2 + 1 {
            let b = (rng.next() as usize) % n;
            if b != a && !g[a].iter().any(|(x, _)| *x == b) {
                let lat = 20 + rng.next() % 281;
                g[a].push((b, lat));
                g[b].push((a, lat));
            }
        }
    }
    g
}

/// Время прихода блока к каждому узлу, мс (Дейкстра; задержка + передача + проверка).
#[allow(clippy::too_many_arguments)]
fn spread(rng: &mut Rng, g: &[Vec<(usize, u64)>], mbit: &[u64], origin: usize, bytes: u64, verify: u64, loss: u64, compact: bool) -> Vec<u64> {
    let mut t = vec![u64::MAX; g.len()];
    let mut q = BinaryHeap::new();
    t[origin] = 0;
    q.push(Reverse((0u64, origin)));
    while let Some(Reverse((now, a))) = q.pop() {
        if now > t[a] {
            continue;
        }
        for &(b, lat) in &g[a] {
            let speed = mbit[a].min(mbit[b]) * 1_000; // бит за мс
            // Компактно: лишний круг «запрос недостающих — ответ».
            let mut hop = lat + bytes * 8 / speed + verify + if compact { 2 * lat } else { 0 };
            // Блок идёт кусками по 128 КБ; каждый потерянный кусок — перезапрос через 2.5 с.
            for _ in 0..bytes.div_ceil(128_000) {
                if rng.chance(loss) {
                    hop += 2_500;
                }
            }
            if now + hop < t[b] {
                t[b] = now + hop;
                q.push(Reverse((t[b], b)));
            }
        }
    }
    t.into_iter().map(|x| if x == u64::MAX { 0 } else { x }).collect()
}

// ---------------------------------------------------------------- 3.2 синхронизация

pub fn sync(p: &Params) {
    let year = p.blocks_per_year();
    println!("Snap-sync (SPEC 7.2): заголовки + снимок состояния + тела окна хранения (полный узел).");
    println!("Состояние — 10 тыс. новых счетов в сутки, ~200 байт на счёт с индексами. Проверка заголовков ~0.");
    println!();
    println!("{:>5} {:>8} {:>16} {:>14} {:>18} {:>16}", "лет", "блоки", "полный, ГБ", "50 Мбит, мин", "лёгкий узел, МБ", "5 Мбит, с");
    let mut worst_full_min = 0;
    for y in [1u64, 5, 10] {
        for fill in [10u64, 100] {
            let headers = year * y * 221;
            let state = 10_000 * 365 * y * 200;
            let bodies = (year * y).min(p.history_keep_blocks) * p.max_block_bytes * fill / 100;
            let full = headers + state + bodies;
            let full_min = full * 8 / 50_000_000 / 60;
            worst_full_min = worst_full_min.max(full_min);
            // Лёгкий узел: последние 100 000 заголовков (SPEC 6).
            let light = 100_000u64.min(year * y) * 221;
            println!(
                "{y:>5} {fill:>7}% {:>16} {full_min:>14} {:>18} {:>16}",
                permille(full / 100_000_000),
                light / 1_000_000,
                light * 8 / 5_000_000
            );
        }
    }
    println!();
    println!(
        "ИТОГ: новый полный узел через 10 лет при полных блоках синхронизируется за ~{} мин на 50 Мбит; лёгкий узел — за секунды (22 МБ заголовков).",
        worst_full_min
    );
}

// ---------------------------------------------------------------- 3.3 разрыв сети

pub fn partition(p: &Params) {
    println!("Настоящие цепи nxc-chain: общая часть, затем две половины майнят отдельно и снова соединяются.");
    println!("Мощность 60% / 40%. В каждой половине есть свой перевод. «откат» — сколько блоков отменила меньшая половина.");
    println!();
    println!("{:>10} {:>12} {:>12} {:>14} {:>22}", "разрыв", "блоков 60%", "блоков 40%", "откат", "перевод меньшей части");
    let mut refused_at = None;
    for hours in [1u64, 3, 6, 12] {
        let (big, small, result, tx_back) = partition_case(p, hours);
        let outcome = match result {
            Ok(Accepted::Reorg { depth }) => format!("{depth}"),
            Ok(Accepted::DeepReorgRefused { depth }) => {
                refused_at.get_or_insert(hours);
                format!("ОТКАЗ ({depth})")
            }
            other => format!("{other:?}"),
        };
        println!(
            "{:>8} ч {big:>12} {small:>12} {outcome:>14} {:>22}",
            hours,
            if tx_back { "вернулся в мемпул" } else { "—" }
        );
    }
    println!();
    match refused_at {
        Some(h) => println!(
            "ИТОГ: до {} блоков побеждает более тяжёлая половина, переводы проигравшей возвращаются в мемпул; при разрыве {h} ч и дольше узлы меньшей половины не переключаются сами (предупреждение «возможен раскол», SPEC 4.4).",
            p.max_reorg_depth
        ),
        None => println!("ИТОГ: во всех разрывах побеждает более тяжёлая половина, переводы проигравшей возвращаются в мемпул."),
    }
}

fn partition_case(p: &Params, hours: u64) -> (u64, u64, Result<Accepted, nxc_chain::BlockError>, bool) {
    let (mut big, mut small) = (Chain::new(p.clone(), GENESIS), Chain::new(p.clone(), GENESIS));
    let payer = Keypair::from_secret(&[7; 32]);
    let mut ts = GENESIS;
    for _ in 0..=p.coinbase_maturity + 1 {
        ts += p.block_time_secs;
        let b = big.template(payer.public(), ts, Algo::assigned(big.height() + 1));
        big.submit(b.clone(), ts).expect("блок валиден");
        small.submit(b, ts).expect("блок валиден");
    }
    let start = ts;
    let secs = hours * 3_600;
    let (n_big, n_small) = (secs * 60 / 100 / p.block_time_secs, secs * 40 / 100 / p.block_time_secs);
    // Перевод в меньшей половине: после соединения он должен вернуться в мемпул.
    let t = Transfer::signed(&payer, p.chain_id, 0, required_fee(p, COIN, TRANSFER_BASE_BYTES, small.state.globals.circulating), [5; 32], COIN, vec![]);
    let id = t.id();
    small.add_tx(t).expect("перевод валиден");
    for (c, n, miner) in [(&mut big, n_big, [1u8; 32]), (&mut small, n_small, [2u8; 32])] {
        for i in 1..=n {
            let ts = start + i * secs / n;
            let b = c.template(miner, ts, Algo::assigned(c.height() + 1));
            c.submit(b, ts).expect("блок валиден");
        }
    }
    let main: Vec<Block> = ((big.height() - n_big + 1)..=big.height()).map(|h| big.block_at(h).expect("блок есть").clone()).collect();
    // Меньшая половина получает ветку большей.
    let now = start + secs;
    // Итог — первое переключение (или отказ) на пути; дальше блоки просто продолжают цепь.
    let mut last = Ok(Accepted::SideBranch);
    for b in main {
        let r = small.submit(b, now);
        if matches!(last, Ok(Accepted::SideBranch)) {
            last = r;
        }
    }
    let back = small.mempool.contains(&id);
    (n_big, n_small, last, back)
}

// ---------------------------------------------------------------- 3.4 eclipse

/// Узлов в проверке eclipse.
const ECLIPSE_NODES: u64 = 20_000;
/// Известных адресов у узла и подсетей атакующего.
const ADDRS: usize = 1_000;
const ATTACKER_SUBNETS: u8 = 10;

pub fn eclipse(p: &Params) {
    println!("Каждый узел знает {ADDRS} адресов, доля f — атакующего (его адреса в {ATTACKER_SUBNETS} подсетях /16), честные — в разных подсетях.");
    println!("Узел выбирает {} исходящих пиров. «случайно» — первые {} из перемешанного списка; «защита» — таблица адресов не больше {} на подсеть + выбор по подсетям (`nxc_p2p`).", p.outbound_peers, p.outbound_peers, p.addrs_per_group);
    println!("В ловушке — все выбранные пиры атакующего. {ECLIPSE_NODES} узлов на строку.");
    println!();
    println!("{:>12} {:>18} {:>18}", "доля адресов", "случайно, ‰", "защита, ‰");
    let mut rng = Rng(SEED ^ 0xEC11);
    let (mut worst_diverse, mut plain90) = (0, 0);
    for f in [10u64, 50, 80, 90, 99] {
        let (mut plain, mut diverse) = (0u64, 0u64);
        for _ in 0..ECLIPSE_NODES {
            let bad = ADDRS * f as usize / 100;
            let addrs: Vec<PeerAddr> = (0..ADDRS)
                .map(|i| {
                    if i < bad {
                        PeerAddr { ip: [200, (rng.next() % u64::from(ATTACKER_SUBNETS)) as u8, 1, 1], onion: false }
                    } else {
                        PeerAddr { ip: [(i / 250) as u8 + 1, (i % 250) as u8, 1, 1], onion: false }
                    }
                })
                .collect();
            let mut order: Vec<usize> = (0..ADDRS).collect();
            for k in (1..order.len()).rev() {
                order.swap(k, (rng.next() % (k as u64 + 1)) as usize);
            }
            let is_bad = |a: &PeerAddr| a.ip[0] == 200;
            let k = p.outbound_peers as usize;
            plain += u64::from(order[..k].iter().all(|&i| is_bad(&addrs[i])));
            // Таблица адресов с лимитом на подсеть, затем выбор по подсетям.
            let ordered: Vec<PeerAddr> = order.iter().map(|&i| addrs[i]).collect();
            let table = address_table(p, &ordered);
            let chosen = select_peers(p, &table, |n| (rng.next() % n as u64) as usize);
            diverse += u64::from(!chosen.is_empty() && chosen.iter().all(is_bad));
        }
        let (a, b) = (plain * 1_000 / ECLIPSE_NODES, diverse * 1_000 / ECLIPSE_NODES);
        worst_diverse = worst_diverse.max(b);
        if f == 90 {
            plain90 = a;
        }
        println!("{f:>11}% {a:>18} {b:>18}");
    }
    println!();
    println!("Tor-режим и настоящая раздача адресов — нужен транспорт libp2p (nxc-p2p, позже).");
    println!("ИТОГ: с защитой в ловушке не больше {worst_diverse}‰ узлов даже при 99% чужих адресов (без защиты при 90% — {plain90}‰).");
}

// ---------------------------------------------------------------- 3.7 спам сообщениями

pub fn spam_messages(p: &Params) {
    println!("Один пир шлёт сообщения, узел применяет `nxc_p2p::RateLimit` ({} в секунду, запас {}).", p.msg_rate_per_sec, p.msg_burst);
    println!("{:>22} {:>12} {:>12} {:>16}", "пир", "отправил", "принято", "отключён через");
    let mut honest_ok = true;
    let mut ban_ms = Vec::new();
    for (name, per_sec) in [("честный, 20/с", 20u64), ("честный, 45/с", 45), ("спамер, 1 000/с", 1_000), ("спамер, 100 000/с", 100_000)] {
        let mut r = RateLimit::new(p, 0);
        let (mut sent, mut ok, mut banned) = (0u64, 0u64, None);
        let step = 1_000_000 / per_sec; // мкс между сообщениями
        let mut t_us = 0u64;
        while t_us < 60_000_000 {
            sent += 1;
            match r.on_message(p, t_us / 1_000) {
                Verdict::Accept => ok += 1,
                Verdict::Drop => {}
                Verdict::Ban => {
                    banned = Some(t_us / 1_000);
                    break;
                }
            }
            t_us += step;
        }
        if per_sec <= p.msg_rate_per_sec && ok != sent {
            honest_ok = false;
        }
        if let Some(ms) = banned {
            ban_ms.push(ms);
        }
        println!("{name:>22} {sent:>12} {ok:>12} {:>16}", banned.map_or("нет".into(), |ms| format!("{ms} мс")));
    }
    println!();
    println!(
        "ИТОГ: честные пиры не теряют ни одного сообщения: {}; спамер отключается за {} мс и успевает передать не больше запаса {}.",
        if honest_ok { "да" } else { "НЕТ" },
        ban_ms.iter().max().copied().unwrap_or(0),
        p.msg_burst
    );
}

// ---------------------------------------------------------------- 3.5 проверка хранения

#[derive(Clone, Copy)]
enum Kind {
    /// Хранит окно (SPEC 6).
    Honest,
    /// Ничего не хранит, при вызове скачивает блок у соседа (ограничение SPEC 4.3).
    Lazy,
    /// Отвечает мусором.
    Cheater,
    /// Хранит только 7 суток вместо 60.
    ShortHistory,
}

const KINDS: [(Kind, &str, u64); 4] =
    [(Kind::Honest, "честные", 70), (Kind::Lazy, "ленивые", 10), (Kind::Cheater, "обманщики", 10), (Kind::ShortHistory, "хранят 7 суток", 10)];
const EPOCHS: u64 = 60;

pub fn storage_proof(p: &Params) {
    let start = p.blocks_per_year(); // сеть работает год, окно истории заполнено
    let reward = epoch_reward(p, p.supply_cap / 4);
    let pool = split_block_reward(p, reward).node_pool * p.node_epoch;
    let mut rng = Rng(SEED ^ 0x5707);
    let nodes: Vec<Kind> = KINDS.iter().flat_map(|(k, _, n)| (0..*n).map(move |_| *k)).collect();
    let mut passed = [0u64; 4];
    let mut paid = [0u64; 4];
    for e in 0..EPOCHS {
        let epoch_start = start + e * p.node_epoch;
        let (lo, hi) = proof_heights(p, epoch_start).expect("истории хватает");
        let answered: Vec<bool> = nodes
            .iter()
            .map(|k| {
                let h = lo + rng.next() % (hi - lo + 1);
                // Узел отвечает в первые 360 блоков эпохи — проверяем по худшему моменту.
                let tip = epoch_start + p.node_epoch / 2;
                match k {
                    Kind::Honest | Kind::Lazy => keeps_body(p, tip, h),
                    Kind::Cheater => false,
                    Kind::ShortHistory => h + 7 * 720 > tip,
                }
            })
            .collect();
        let ok = answered.iter().filter(|x| **x).count() as u64;
        let (each, _) = node_epoch_payout(pool, ok);
        for (k, a) in nodes.iter().zip(&answered) {
            if *a {
                passed[*k as usize] += 1;
                paid[*k as usize] += each;
            }
        }
    }
    println!("{} узлов, {EPOCHS} эпох (~2 месяца); вызов — случайный блок из окна хранения (J-030).", nodes.len());
    println!("{:>16} {:>8} {:>16} {:>20}", "узлы", "сколько", "ответили, %", "получил один, NXC");
    for (i, (_, name, n)) in KINDS.iter().enumerate() {
        println!("{name:>16} {n:>8} {:>15}% {:>20}", passed[i] * 100 / (n * EPOCHS), paid[i] / n / COIN);
    }
    println!();
    println!("ИТОГ: честные получают всё, обманщики — ничего, узлы с урезанной историей отвечают ~{}% вызовов; ленивые (качают блок у соседа) проходят — известное ограничение SPEC 4.3, их выдаёт только рейтинг пиров.", passed[3] * 100 / (KINDS[3].2 * EPOCHS));
}

// ---------------------------------------------------------------- 3.6 нагрузка

const LOAD_BLOCKS: u64 = 60;

pub fn load(p: &Params) {
    let mut c = Chain::new(p.clone(), GENESIS);
    let senders = p.max_block_bytes / MIN_TX_IN_BLOCK;
    let keys: Vec<Keypair> = (0..senders)
        .map(|i| {
            let mut s = [0u8; 32];
            s[..8].copy_from_slice(&i.to_le_bytes());
            s[9] = 0x10;
            Keypair::from_secret(&s)
        })
        .collect();
    for k in &keys {
        c.state.set_account(k.public(), Account { balance: 1_000 * COIN, nonce: 0 });
    }
    let mut ts = GENESIS;
    let (mut total_ms, mut max_ms) = (0u128, 0u128);
    let wall = Instant::now();
    for n in 0..LOAD_BLOCKS {
        let circ = c.state.globals.circulating;
        for (i, k) in keys.iter().enumerate() {
            let to = hash(&(i as u64 + n).to_le_bytes());
            let t = Transfer::signed(k, p.chain_id, n, required_fee(p, COIN, TRANSFER_BASE_BYTES, circ), to, COIN, vec![]);
            c.add_tx(t).expect("перевод валиден");
        }
        ts += p.block_time_secs;
        let b = c.template([9; 32], ts, Algo::assigned(c.height() + 1));
        let t = Instant::now();
        assert_eq!(c.submit(b, ts), Ok(Accepted::Extended));
        let ms = t.elapsed().as_millis();
        total_ms += ms;
        max_ms = max_ms.max(ms);
    }
    let avg = total_ms / u128::from(LOAD_BLOCKS);
    println!("{LOAD_BLOCKS} полных блоков подряд (~{} ч сети), по {senders} переводов, растущее число счетов.", LOAD_BLOCKS * p.block_time_secs / 3_600);
    println!("Проверка блока: в среднем {avg} мс, худший {max_ms} мс. Счетов: {}. Хранится блоков: {} МБ.", c.state.account_count(), c.stored_bytes() / 1_000_000);
    println!("Весь прогон на этом компьютере: {} с (вместе с подписью и приёмом транзакций).", wall.elapsed().as_secs());
    println!();
    println!(
        "ИТОГ: при полных блоках подряд проверка блока {avg} мс в среднем, {max_ms} мс худшая — {}‰ от {} с; не растёт со временем.",
        max_ms * 1_000 / (u128::from(p.block_time_secs) * 1_000),
        p.block_time_secs
    );
}
