//! Переполненные блоки и спам (TEST_PLAN, этап 2, п. 1).
//!
//! Настоящий мемпул (`nxc_chain::Mempool`, лимит из параметров) и настоящий отбор
//! «по комиссии, затем по времени прихода» с лимитом блока 1 МБ. Подписи не
//! проверяются — здесь важны очередь и место в блоке, проверку подписей меряет `verify-time`.
//!
//! Люди: 30% — мелкие платежи (до 0.04 NXC, обязательная комиссия — минимальная 0.0001),
//! 70% — обычные (1–100 NXC, 0.25% от суммы). Кошелёк людей (если включён в сценарии)
//! предлагает комиссию, которая обгоняет очередь на один блок (`Mempool::fee_to_enter`, J-029).
//! Спамер шлёт переводы по 1 атому с минимальной комиссией за их размер с множества счетов.

use std::collections::HashMap;

use nxc_chain::block::tx_budget;
use nxc_chain::chain::MIN_TX_IN_BLOCK;
use nxc_chain::tx::{LEN_PREFIX, TRANSFER_BASE_BYTES};
use nxc_chain::{Mempool, Transfer};
use nxc_consensus::fee::{min_fee_for_size, required_fee};
use nxc_consensus::{COIN, Params};
use nxc_crypto::Hash;

use crate::model::{Rng, SEED};

/// Блоков на сценарий: сутки.
const BLOCKS: u64 = 720;
/// Узлов в равновесии (J-025) — для оценки места под их ежедневные проверки.
const NODES: u64 = 2_800;
/// Примерный размер `NODE_PROOF`: поля + транзакция до 419 байт + путь Меркла 13 × 32.
const NODE_PROOF_BYTES: u64 = 4 + 1 + 32 + 8 + 8 + 419 + 13 * 32 + 64;

struct Scenario {
    name: &'static str,
    /// Поток людей и спама, % от вместимости блока.
    users: u64,
    spam: u64,
    spam_memo: usize,
    /// Спамер платит во столько раз больше минимальной комиссии.
    spam_fee_multiple: u64,
    /// Кошелёк людей подсказывает комиссию.
    wallet_hint: bool,
}

const fn sc(name: &'static str, users: u64, spam: u64, spam_memo: usize, spam_fee_multiple: u64, wallet_hint: bool) -> Scenario {
    Scenario { name, users, spam, spam_memo, spam_fee_multiple, wallet_hint }
}

const SCENARIOS: [Scenario; 6] = [
    sc("обычно: люди 50% блока", 50, 0, 0, 1, true),
    sc("перегрузка: люди 150% блока", 150, 0, 0, 1, true),
    sc("спам 200% + люди 50%, без подсказки кошелька (как было)", 50, 200, 0, 1, false),
    sc("спам 200% + люди 50%, с подсказкой", 50, 200, 0, 1, true),
    sc("спам 100% с memo 256 + люди 50%, с подсказкой", 50, 100, 256, 1, true),
    sc("спам 200% по 10× минимума + люди 50%, с подсказкой", 50, 200, 0, 10, true),
];

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Class {
    Small,
    Normal,
    Spam,
}

const CLASSES: [(Class, &str); 3] = [(Class::Normal, "обычные"), (Class::Small, "мелкие"), (Class::Spam, "спам")];

#[derive(Default)]
struct Stats {
    sent: u64,
    included: u64,
    waits: Vec<u64>,
    fees: u64,
}

pub fn run(p: &Params) {
    let budget = tx_budget(p.max_block_bytes);
    let capacity = budget / MIN_TX_IN_BLOCK;
    println!(
        "Сеть: {}. Блок {} байт ≈ {capacity} переводов без memo. Мемпул {} МБ. {BLOCKS} блоков (сутки) на сценарий.",
        p.name,
        p.max_block_bytes,
        p.mempool_max_bytes / 1_000_000
    );
    println!("«ждали» — сколько блоков от отправки до блока: середина / 95% / самый долгий. «не попали» — отказ мемпула,");
    println!("вытеснены или так и не дождались к концу суток. Мелкие платежи (до 0.04 NXC) платят столько же, сколько спам.");

    let mut small_blocked = Vec::new();
    let mut spam_paid = Vec::new();
    for sc in &SCENARIOS {
        println!();
        println!("== {} ==", sc.name);
        let (stats, peak) = simulate(p, sc, capacity, budget);
        if sc.spam > 0 {
            spam_paid.push((sc.name, stats[&Class::Spam].fees / COIN));
        }
        println!("Мемпул в пике: {} МБ.", peak / 1_000_000);
        println!("{:>9} {:>10} {:>18} {:>11} {:>16}", "кто", "отправили", "ждали, блоков", "не попали", "комиссии, NXC");
        for (class, name) in CLASSES {
            let s = &stats[&class];
            if s.sent == 0 {
                continue;
            }
            let lost = s.sent - s.included;
            println!(
                "{:>9} {:>10} {:>18} {:>10}% {:>16}",
                name,
                s.sent,
                if class == Class::Spam { "—".into() } else { waits(&s.waits) },
                lost * 100 / s.sent,
                s.fees / COIN
            );
            if class == Class::Small {
                small_blocked.push((sc.name, lost * 100 / s.sent));
            }
        }
    }

    let spam_day = capacity * (86_400 / p.block_time_secs) * min_fee_for_size(p, TRANSFER_BASE_BYTES);
    let memo_day = (budget / (MIN_TX_IN_BLOCK + 256)) * (86_400 / p.block_time_secs) * min_fee_for_size(p, TRANSFER_BASE_BYTES + 256);
    println!();
    println!(
        "ИТОГ: забить все блоки на сутки стоит ~{} NXC (переводы без memo) и ~{} NXC (memo 256) — memo больше не дешевле.",
        spam_day / COIN,
        memo_day / COIN
    );
    for (name, lost) in &small_blocked {
        if name.starts_with("спам") {
            println!("ИТОГ: {name} — мелких платежей не прошло {lost}%.");
        }
    }
    for (name, paid) in &spam_paid {
        println!("ИТОГ: {name} — спамер заплатил {paid} NXC за сутки.");
    }
    let day_bytes = p.max_block_bytes * (86_400 / p.block_time_secs);
    println!(
        "ИТОГ: проверки {NODES} узлов занимают ~{} КБ в сутки — {}‰ места в блоках.",
        NODES * NODE_PROOF_BYTES / 1_000,
        NODES * NODE_PROOF_BYTES * 1_000 / day_bytes
    );
}

fn waits(w: &[u64]) -> String {
    if w.is_empty() {
        return "—".into();
    }
    let mut v = w.to_vec();
    v.sort_unstable();
    format!("{} / {} / {}", v[v.len() / 2], v[v.len() * 95 / 100], v[v.len() - 1])
}

fn simulate(p: &Params, sc: &Scenario, capacity: u64, budget: u64) -> (HashMap<Class, Stats>, u64) {
    let mut pool = Mempool::new(p.mempool_max_bytes);
    let mut rng = Rng(SEED ^ sc.users ^ (sc.spam << 16));
    let mut stats: HashMap<Class, Stats> = CLASSES.iter().map(|(c, _)| (*c, Stats::default())).collect();
    let mut pending: HashMap<Hash, (Class, u64, u64)> = HashMap::new(); // класс, блок отправки, комиссия
    let mut sender = 0u64;
    let mut peak = 0;
    let circ = p.supply_cap / 2;
    let spam_fee = min_fee_for_size(p, TRANSFER_BASE_BYTES + sc.spam_memo as u64) * sc.spam_fee_multiple;

    for block in 0..BLOCKS {
        // Подсказка кошелька: один раз на блок (очередь за 120 с меняется мало).
        let hint = if sc.wallet_hint { pool.fee_to_enter(budget, TRANSFER_BASE_BYTES).unwrap_or(0) } else { 0 };
        let users = capacity * sc.users / 100;
        let spam = capacity * sc.spam / 100;
        // Перемешиваем приход людей и спама внутри 120 секунд.
        let mut left = [users, spam];
        while left[0] + left[1] > 0 {
            let is_user = rng.next() % (left[0] + left[1]) < left[0];
            let (class, amount, memo) = if is_user {
                left[0] -= 1;
                if rng.chance(30) {
                    (Class::Small, COIN / 100 + rng.next() % (COIN * 3 / 100), 0)
                } else {
                    (Class::Normal, COIN + rng.next() % (99 * COIN), 0)
                }
            } else {
                left[1] -= 1;
                (Class::Spam, 1, sc.spam_memo)
            };
            sender += 1;
            let size = TRANSFER_BASE_BYTES + memo as u64;
            let required = required_fee(p, amount, size, circ);
            let fee = if class == Class::Spam { required * sc.spam_fee_multiple } else { required.max(hint) };
            let mut from = [0u8; 32];
            from[..8].copy_from_slice(&sender.to_le_bytes());
            let tx = Transfer { chain_id: p.chain_id, from, nonce: 0, fee, to: [1; 32], amount, memo: vec![0; memo], auth: nxc_chain::Auth::Key([0; 64]) };
            let s = stats.get_mut(&class).expect("класс есть");
            s.sent += 1;
            match pool.insert(tx) {
                // Спам не отслеживаем поштучно (его миллионы): считаем при включении.
                Ok(id) if class != Class::Spam => {
                    pending.insert(id, (class, block, fee));
                }
                Ok(_) => {}
                Err(_) => {}
            }
        }
        peak = peak.max(pool.bytes());

        // Майнер: по приоритету, пока есть место.
        let mut room = budget;
        let mut chosen = Vec::new();
        for (id, t) in pool.by_priority() {
            let size = LEN_PREFIX + t.size();
            if size > room {
                if room < MIN_TX_IN_BLOCK {
                    break;
                }
                continue;
            }
            room -= size;
            chosen.push(id);
        }
        for id in chosen {
            pool.remove(&id);
            let (class, sent_at, fee) = pending.remove(&id).unwrap_or((Class::Spam, block, spam_fee));
            let s = stats.get_mut(&class).expect("класс есть");
            s.included += 1;
            if class != Class::Spam {
                s.waits.push(block - sent_at);
            }
            s.fees += fee;
        }
    }
    (stats, peak)
}
