//! Этап 4 (TEST_PLAN): перед запуском — то, что можно проверить без живых людей.
//!
//! - `testnet`: трое суток тестовой сети на настоящих цепях: майнинг по модели мощности,
//!   скачок мощности, уход RandomX на 6 часов (запасной выход), поток переводов.
//! - `upgrade`: обновления программы — старые узлы не принимают блоки нового формата
//!   до включения правил, лаунчер не даёт откатить версию.
//!
//! Публичный testnet с внешними майнерами и независимый аудит людьми — не автоматизируются.

use nxc_chain::tx::TRANSFER_BASE_BYTES;
use nxc_chain::{BlockError, Chain, Transfer};
use nxc_consensus::algo::Algo;
use nxc_consensus::fee::required_fee;
use nxc_consensus::params::TESTNET;
use nxc_consensus::versionbits::BLOCK_FORMAT;
use nxc_consensus::{COIN, Params};
use nxc_crypto::Keypair;
use nxc_p2p::upgrade_allowed;

use crate::model::{BASE_KP, BASE_RX, Rng, SEED, solve_seconds_capped};

const GENESIS: u64 = 1_700_000_000;
const DAYS: u64 = 3;
/// Переводов в каждом блоке.
const TX_PER_BLOCK: u64 = 50;

pub fn testnet(_p: &Params) {
    let p = &TESTNET;
    let mut params = p.clone();
    params.initial_difficulty = [BASE_RX * u128::from(p.block_time_secs), BASE_KP * u128::from(p.block_time_secs)];
    let mut c = Chain::new(params, GENESIS);
    let p = c.p.clone();
    let mut rng = Rng(SEED ^ 0x7E57);
    let miner = Keypair::from_secret(&[3; 32]);
    let users: Vec<Keypair> = (0..TX_PER_BLOCK).map(|i| Keypair::from_secret(&[i as u8 + 100; 32])).collect();
    let day = 86_400;
    let end = GENESIS + DAYS * day;
    let (mut longest, mut fallback_blocks, mut txs_ok) = (0u64, 0u64, 0u64);
    let mut phase_blocks = [0u64; 3];
    let mut phase_time = [0u64; 3];

    while c.tip_header().timestamp < end {
        let parent = c.tip_header().timestamp;
        let t_rel = parent - GENESIS;
        // Сутки 1 — обычная мощность; сутки 2 — ×10; сутки 3 — RandomX ушёл на первые 6 часов.
        let phase = (t_rel / day) as usize;
        let hr = match phase {
            0 => [BASE_RX, BASE_KP],
            1 => [BASE_RX * 10, BASE_KP * 10],
            _ if t_rel % day < 6 * 3_600 => [0, BASE_KP],
            _ => [BASE_RX, BASE_KP],
        };
        let d = c.difficulties_after(&c.tip());
        let h = c.height() + 1;
        let assigned = Algo::assigned(h);
        let other = if assigned == Algo::RandomX { Algo::KawPow } else { Algo::RandomX };
        let mut best: Option<(i64, Algo)> = None;
        for (a, open) in [(assigned, 0i64), (other, p.fallback_after as i64)] {
            let cap = best.map_or(i64::MAX / 2, |b| b.0) - open;
            if hr[a as usize] == 0 || cap <= 0 {
                continue;
            }
            if let Some(t) = solve_seconds_capped(&mut rng, hr[a as usize], d[a as usize], cap) {
                best = Some((open + t, a));
            }
        }
        let (secs, algo) = best.expect("хоть один алгоритм работает");
        let ts = parent + secs as u64;
        fallback_blocks += u64::from(algo != assigned);
        longest = longest.max(secs as u64);
        phase_blocks[phase.min(2)] += 1;
        phase_time[phase.min(2)] += secs as u64;

        // Переводы: пользователи получают монеты от майнера, потом шлют их друг другу.
        if c.state.account(&miner.public()).balance > 100 * COIN {
            let circ = c.state.globals.circulating;
            let mut nonce = c.state.account(&miner.public()).nonce;
            for u in &users {
                let t = Transfer::signed(&miner, p.chain_id, nonce, required_fee(&p, COIN, TRANSFER_BASE_BYTES, circ), u.public(), COIN, vec![]);
                if c.add_tx(t).is_ok() {
                    nonce += 1;
                }
            }
        }
        let block = c.template(miner.public(), ts, algo);
        txs_ok += block.txs.len() as u64 - 1;
        c.submit(block, ts).expect("блок тестовой сети валиден");
    }

    println!("Сеть: {} ({} с на блок). {DAYS} суток на настоящей цепи, все блоки проверены целиком.", p.name, p.block_time_secs);
    println!("{:>34} {:>8} {:>14}", "сутки", "блоков", "средний блок, с");
    for (i, name) in ["1: обычная мощность", "2: мощность ×10", "3: RandomX ушёл на 6 ч"].iter().enumerate() {
        println!("{name:>34} {:>8} {:>14}", phase_blocks[i], phase_time[i] / phase_blocks[i].max(1));
    }
    println!("Запасных блоков: {fallback_blocks}. Самый долгий блок: {} мин. Переводов в блоках: {txs_ok}.", longest / 60);
    println!();
    println!(
        "ИТОГ: {} суток тестовой сети прошли без ошибок: {} блоков, {txs_ok} переводов; при скачке мощности ×10 и уходе RandomX сеть не встала (самый долгий блок {} мин).",
        DAYS,
        c.height(),
        longest / 60
    );
}

pub fn upgrade(p: &Params) {
    let mut c = Chain::new(p.clone(), GENESIS);
    let ts = GENESIS + p.block_time_secs;
    let mut b = c.template([1; 32], ts, Algo::assigned(1));
    b.header.version = (BLOCK_FORMAT + 1) << 24;
    let new_format = c.submit(b, ts);
    let old_rejects = new_format == Err(BlockError::BadFormat);
    let good = c.template([1; 32], ts, Algo::assigned(1));
    let old_still_works = c.submit(good, ts).is_ok();

    let cases = [((1, 2, 3), (1, 2, 4), true), ((1, 2, 3), (2, 0, 0), true), ((1, 2, 3), (1, 2, 3), false), ((1, 2, 3), (1, 1, 9), false), ((2, 0, 0), (1, 9, 9), false)];
    let rollback_ok = cases.iter().all(|(cur, new, want)| upgrade_allowed(*cur, *new) == *want);
    println!("Старый узел получает блок нового формата (биты 24–31 = {}): {:?}.", BLOCK_FORMAT + 1, new_format);
    println!("Обычный блок после этого принимается: {}.", if old_still_works { "да" } else { "НЕТ" });
    println!("Лаунчер: обновления 1.2.3→1.2.4 и →2.0.0 разрешены, на ту же и на старые версии — нет: {}.", if rollback_ok { "да" } else { "НЕТ" });
    println!("Когда новые правила включаются голосованием — проверки 1.7 и 1.7т.");
    println!();
    println!(
        "ИТОГ: старые узлы отвергают блоки нового формата и продолжают работать: {}; откат версии программы запрещён: {}.",
        if old_rejects && old_still_works { "да" } else { "НЕТ" },
        if rollback_ok { "да" } else { "НЕТ" }
    );
    assert!(old_rejects && old_still_works && rollback_ok, "проверка обновлений не прошла");
}
