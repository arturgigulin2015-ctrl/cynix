//! Вес цепи (SPEC 3.1): сколько мощности нужно атакующему, чтобы его приватная
//! ветка перевесила честную.
//!
//! Честная сеть разогревается, затем от одной точки растут две ветки:
//! - честная — вся мощность сети, метки = реальное время;
//! - приватная — только мощность атакующего, метки тоже реальные (врать в будущее
//!   нельзя: при публикации каждая метка должна быть ≤ часы узла + FTL).
//!
//! Алгоритм назначается по высоте (SPEC 2.1), поэтому атакующий с одним алгоритмом
//! каждый второй блок находит только через запасной выход (через 20 мин).
//! Отдельно: честные майнеры одного алгоритма ушли в момент развилки — честная ветка
//! тоже идёт через запасной выход, атакующему нужно перевесить её меньшей мощностью.
//! До J-016 алгоритм назначался хешем, и атакующий «перебирал» блоки (J-015).

use nxc_consensus::Params;
use nxc_consensus::algo::{Algo, check_algo, lwma_solvetime};
use nxc_consensus::chainwork::{add_weight, block_weight};
use nxc_consensus::lwma::{LwmaSample, next_difficulty};
use nxc_consensus::timestamp::{check_timestamp, median_time_past};

use crate::model::{BASE_KP, BASE_RX, Rng, SEED, solve_seconds_capped};

const WARMUP: u64 = 2_000;
const FORKS: u64 = 200;

#[derive(Clone)]
struct Chain {
    stamps: Vec<u64>,
    history: [Vec<LwmaSample>; 2],
}

struct Attacker {
    name: &'static str,
    /// Мощность атакующего в долях честной мощности каждого алгоритма, %.
    pct: [u128; 2],
    /// Честная мощность в ветке после развилки, % [RandomX, KawPoW] (100 — все на месте).
    honest_pct: [u128; 2],
}

const ALL: [u128; 2] = [100, 100];

const ATTACKERS: [Attacker; 11] = [
    Attacker { name: "оба алгоритма ×0.9", pct: [90, 90], honest_pct: ALL },
    Attacker { name: "оба алгоритма ×1.1", pct: [110, 110], honest_pct: ALL },
    Attacker { name: "только KawPoW ×3", pct: [0, 300], honest_pct: ALL },
    Attacker { name: "только KawPoW ×40", pct: [0, 4_000], honest_pct: ALL },
    Attacker { name: "только RandomX ×40", pct: [4_000, 0], honest_pct: ALL },
    Attacker { name: "KawPoW ×10 + RandomX ×0.2", pct: [20, 1_000], honest_pct: ALL },
    Attacker { name: "KawPoW ×3 + RandomX ×0.5", pct: [50, 300], honest_pct: ALL },
    Attacker { name: "RX ушёл; KawPoW ×0.5", pct: [0, 50], honest_pct: [0, 100] },
    Attacker { name: "RX ушёл; KawPoW ×1.2", pct: [0, 120], honest_pct: [0, 100] },
    Attacker { name: "KP ушёл; RandomX ×0.5", pct: [50, 0], honest_pct: [100, 0] },
    Attacker { name: "KP ушёл; RandomX ×1.2", pct: [120, 0], honest_pct: [100, 0] },
];

/// Горизонты атаки: 1 час и 100 блоков (глубже узел сам не переключается, SPEC 4.4).
const HORIZONS: [(&str, u64); 2] = [("1 час", 3_600), ("100 блоков", 12_000)];

pub fn run(p: &Params) {
    let mut params = p.clone();
    params.initial_difficulty = [BASE_RX * p.block_time_secs as u128, BASE_KP * p.block_time_secs as u128];
    let p = &params;
    let base = [BASE_RX, BASE_KP];

    println!("Сеть: {}. Вес блока = isqrt(D_rx · D_kp), алгоритм по высоте.", p.name);
    println!("{FORKS} развилок на горизонт; мощность атакующего — от честной мощности того же алгоритма.");
    println!("Вес ветки атакующего — в % от честной (среднее); «побед» — развилок, где его ветка тяжелее.");
    println!();
    println!("{:>27} {:>12} {:>9} {:>11} {:>11} {:>9}", "атакующий", "горизонт", "вес, %", "побед", "его блоков", "честных");

    let mut rng = Rng(SEED);
    let mut chain = Chain { stamps: vec![1_000_000], history: [Vec::new(), Vec::new()] };
    extend(p, &mut chain, &mut rng, base, WARMUP * p.block_time_secs);

    for a in &ATTACKERS {
        let hr = [base[0] * a.pct[0] / 100, base[1] * a.pct[1] / 100];
        let honest = [base[0] * a.honest_pct[0] / 100, base[1] * a.honest_pct[1] / 100];
        for (label, horizon) in HORIZONS {
            let (mut ratio_sum, mut wins, mut blocks, mut honest_blocks) = (0u128, 0u64, 0u64, 0u64);
            let mut fork_rng = Rng(SEED ^ horizon);
            for _ in 0..FORKS {
                // Каждая развилка — от свежей точки честной цепи с полной мощностью.
                extend(p, &mut chain, &mut fork_rng, base, 3_600);
                let (mut h_chain, mut a_chain) = (chain.clone(), chain.clone());
                let (h_w, h_n) = extend(p, &mut h_chain, &mut fork_rng, honest, horizon);
                let (a_w, a_n) = extend(p, &mut a_chain, &mut fork_rng, hr, horizon);
                ratio_sum += a_w * 1000 / h_w.max(1);
                wins += u64::from(a_w > h_w);
                blocks += a_n;
                honest_blocks += h_n;
            }
            let ratio = ratio_sum / u128::from(FORKS);
            println!(
                "{:>27} {:>12} {:>7}.{} {:>5} / {FORKS} {:>11} {:>9}",
                a.name,
                label,
                ratio / 10,
                ratio % 10,
                wins,
                blocks / FORKS,
                honest_blocks / FORKS
            );
        }
    }
}

/// Растит ветку `horizon` секунд реального времени. Возвращает (вес, число блоков).
/// Метки = реальное время; блок, найденный после горизонта, не считается.
fn extend(p: &Params, c: &mut Chain, rng: &mut Rng, hr: [u128; 2], horizon: u64) -> (u128, u64) {
    let start = *c.stamps.last().expect("есть genesis");
    let end = start + horizon;
    let f = p.fallback_after as i64;
    let (mut weight, mut blocks) = (0u128, 0u64);

    loop {
        let parent = *c.stamps.last().expect("есть genesis");
        let limit = (end - parent) as i64;
        if limit <= 0 {
            return (weight, blocks);
        }
        let d = [next_difficulty(p, Algo::RandomX, &c.history[0]), next_difficulty(p, Algo::KawPow, &c.history[1])];
        let assigned = Algo::assigned(c.stamps.len() as u64); // genesis — высота 0
        let other = if assigned == Algo::RandomX { Algo::KawPow } else { Algo::RandomX };

        // Гонка: назначенный ищет сразу, второй — после открытия выхода.
        let mut best: Option<(i64, Algo)> = None;
        for (a, open) in [(assigned, 0), (other, f)] {
            let cap = best.map_or(limit, |b| b.0).saturating_sub(open);
            if hr[a as usize] == 0 || cap <= 0 {
                continue;
            }
            if let Some(t) = solve_seconds_capped(rng, hr[a as usize], d[a as usize], cap) {
                best = Some((open + t, a));
            }
        }
        let Some((elapsed, winner)) = best else { return (weight, blocks) };

        let ts = parent + elapsed as u64;
        let mtp = median_time_past(p, &c.stamps);
        check_timestamp(p, ts, parent, mtp, ts).expect("сценарий нарушил правила меток");
        check_algo(p, assigned, winner, elapsed as u64).expect("сценарий нарушил правило алгоритма");
        let gp = c.stamps.len().checked_sub(2).map(|i| ts - c.stamps[i]);
        let solvetime = lwma_solvetime(p, assigned, winner, elapsed as u64, gp);
        c.history[winner as usize].push(LwmaSample { solvetime, difficulty: d[winner as usize] });
        c.stamps.push(ts);
        weight = add_weight(weight, block_weight(d[0], d[1]));
        blocks += 1;
    }
}
