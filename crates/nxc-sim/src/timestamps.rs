//! Атака метками времени на LWMA (SPEC 3.3, 3.4) — как на Verge в 2018.
//!
//! Атакующий владеет долей мощности RandomX и ставит на своих блоках ложные метки
//! в пределах правил. Честные майнеры ставят реальное время.
//!
//! Алгоритм блока задан высотой (по очереди), поэтому атакующий всегда получает
//! свою долю блоков RandomX. Подделкой меток он может только менять сложность:
//! ускорить или замедлить сеть и перекосить сложности алгоритмов.
//!
//! Правила меток — настоящие, из консенсуса: метка > родителя, > MTP(11), ≤ часы + FTL.
//! Как сеть вела себя без правила «метка > родителя» и с другими FTL — JOURNAL J-010.

use nxc_consensus::Params;
use nxc_consensus::algo::{Algo, lwma_solvetime};
use nxc_consensus::lwma::{LwmaSample, next_difficulty, window_for};
use nxc_consensus::timestamp::{check_timestamp, median_time_past};

use crate::model::{BASE_KP, BASE_RX, Rng, SEED, solve_seconds_capped};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Strategy {
    Honest,
    /// Каждая метка — на максимум вперёд: часы + FTL.
    Future,
    /// Каждая метка — минимально допустимая.
    Past,
    /// Попеременно: вперёд на максимум, назад на минимум.
    Swing,
}

impl Strategy {
    const fn name(self) -> &'static str {
        match self {
            Self::Honest => "честно",
            Self::Future => "будущее",
            Self::Past => "прошлое",
            Self::Swing => "качели",
        }
    }
}

const WARMUP: u64 = 2_000;
const BLOCKS: u64 = 40_000;
/// Блок дольше суток — считаем, что сеть встала.
const STALL: i64 = 86_400;

struct Outcome {
    avg_tenths: i64,
    by_algo_tenths: [i64; 2],
    per_day: u64,
    slowest: i64,
    stalled_at: Option<u64>,
    /// Блоков с коротким окном LWMA, промилле.
    fast_permille: u64,
}

pub fn run(p: &Params) {
    println!(
        "Сеть: {}. Атакующий на RandomX, метки: > родителя, > MTP({}), ≤ часы + {} с.",
        p.name, p.mtp_window, p.future_time_limit
    );
    println!("Время — реальное, блоки {WARMUP}–{}.", WARMUP + BLOCKS);
    println!();
    println!(
        "{:>9} {:>8} {:>12} {:>11} {:>10} {:>11} {:>13} {:>13}",
        "стратегия", "доля RX", "ср. блок, с", "RandomX, с", "KawPoW, с", "блоков/сут", "самый долгий", "окно < 60"
    );
    print_row(Strategy::Honest, 0, &simulate(p, Strategy::Honest, 0));
    for share in [30, 50, 100] {
        for strat in [Strategy::Future, Strategy::Past, Strategy::Swing] {
            print_row(strat, share, &simulate(p, strat, share));
        }
    }
}

fn print_row(s: Strategy, share: u64, o: &Outcome) {
    let t = |x: i64| format!("{}.{}", x / 10, x % 10);
    if let Some(h) = o.stalled_at {
        println!("{:>9} {:>7}%   СЕТЬ ВСТАЛА на блоке {h}: блок не найден за сутки", s.name(), share);
        return;
    }
    println!(
        "{:>9} {:>7}% {:>12} {:>11} {:>10} {:>11} {:>9} мин {:>11}.{}%",
        s.name(),
        share,
        t(o.avg_tenths),
        t(o.by_algo_tenths[0]),
        t(o.by_algo_tenths[1]),
        o.per_day,
        o.slowest / 60,
        o.fast_permille / 10,
        o.fast_permille % 10
    );
}

fn simulate(p: &Params, strat: Strategy, share: u64) -> Outcome {
    let mut params = p.clone();
    params.initial_difficulty = [BASE_RX * p.block_time_secs as u128, BASE_KP * p.block_time_secs as u128];
    let hashrate = [BASE_RX, BASE_KP];

    let mut rng = Rng(SEED);
    let mut now: u64 = 1_000_000;
    let mut stamps: Vec<u64> = vec![now];
    let mut history: [Vec<LwmaSample>; 2] = [Vec::new(), Vec::new()];
    let mut swing_forward = true;
    let mut fast_blocks = 0u64;

    let (mut real_time, mut slowest) = (0i64, 0i64);
    let mut by_algo = [(0i64, 0i64); 2];

    for h in 0..WARMUP + BLOCKS {
        let algo = Algo::assigned(h + 1);
        let a = algo as usize;
        let d = next_difficulty(&params, algo, &history[a]);
        if h >= WARMUP {
            fast_blocks += u64::from(window_for(&params, &history[a]) != params.lwma_window);
        }
        let Some(st_real) = solve_seconds_capped(&mut rng, hashrate[a], d, STALL) else {
            return Outcome { avg_tenths: 0, by_algo_tenths: [0, 0], per_day: 0, slowest: STALL, stalled_at: Some(h), fast_permille: 0 };
        };
        now += st_real as u64;

        let parent = *stamps.last().expect("есть genesis");
        let mtp = median_time_past(&params, &stamps);
        let lowest = mtp.max(parent) + 1;
        let attacker = algo == Algo::RandomX && strat != Strategy::Honest && rng.chance(share);
        let ts = if attacker {
            let forward = match strat {
                Strategy::Future => true,
                Strategy::Past => false,
                Strategy::Swing => {
                    swing_forward = !swing_forward;
                    !swing_forward
                }
                Strategy::Honest => unreachable!(),
            };
            if forward { (now + p.future_time_limit).max(lowest) } else { lowest }
        } else {
            now.max(lowest)
        };
        check_timestamp(&params, ts, parent, mtp, now).expect("сценарий нарушил правила меток");

        let gp = stamps.len().checked_sub(2).map(|i| ts - stamps[i]);
        let solvetime = lwma_solvetime(&params, algo, algo, ts - parent, gp);
        history[a].push(LwmaSample { solvetime, difficulty: d });
        stamps.push(ts);

        if h >= WARMUP {
            real_time += st_real;
            slowest = slowest.max(st_real);
            by_algo[a].0 += 1;
            by_algo[a].1 += st_real;
        }
    }

    let tenths = |(cnt, t): (i64, i64)| if cnt == 0 { 0 } else { t * 10 / cnt };
    Outcome {
        avg_tenths: real_time * 10 / BLOCKS as i64,
        by_algo_tenths: [tenths(by_algo[0]), tenths(by_algo[1])],
        per_day: BLOCKS * 86_400 / real_time as u64,
        slowest,
        stalled_at: None,
        fast_permille: fast_blocks * 1000 / BLOCKS,
    }
}
