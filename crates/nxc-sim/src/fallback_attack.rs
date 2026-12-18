//! Атака на запасной выход (SPEC 3.2, 3.4): ложными метками открыть выход раньше
//! честных майнеров и забирать блоки, назначенные чужому алгоритму.
//!
//! Атакующий — доля мощности KawPoW. Каждый блок — гонка:
//! - майнеры назначенного алгоритма ищут блок сразу;
//! - майнеры второго алгоритма — после открытия выхода. Честные открывают его по
//!   реальному времени, атакующий — на FTL раньше (метка вперёд на максимум).
//!
//! Метка родителя может быть занижена атакующим: тогда выход следующего блока
//! открывается раньше у всех, у атакующего ещё раньше.
//! Каждая метка и алгоритм проверяются правилами консенсуса.
//! Для сравнения прогон повторяется с порогом 12 мин (было до J-012).

use nxc_consensus::Params;
use nxc_consensus::algo::{Algo, check_algo, lwma_solvetime};
use nxc_consensus::lwma::{LwmaSample, next_difficulty};
use nxc_consensus::timestamp::{check_timestamp, median_time_past};

use crate::model::{BASE_KP, BASE_RX, Rng, SEED, solve_seconds_capped};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Strategy {
    Honest,
    /// Метка запасного блока — на FTL вперёд.
    Early,
    /// То же + на обычных своих блоках минимально допустимая метка.
    EarlyLow,
}

impl Strategy {
    const fn name(self) -> &'static str {
        match self {
            Self::Honest => "честно",
            Self::Early => "раннее открытие",
            Self::EarlyLow => "раннее + занижение",
        }
    }
}

const WARMUP: u64 = 2_000;
const BLOCKS: u64 = 100_000;

#[derive(Default)]
struct Outcome {
    real_time: i64,
    fallback: u64,
    attacker: u64,
    attacker_fallback: u64,
}

impl Outcome {
    fn per_day(&self, n: u64) -> u64 {
        n * 86_400 / self.real_time as u64
    }
}

pub fn run(p: &Params) {
    run_threshold(p);
    let mut early = p.clone();
    early.fallback_after = 720;
    println!();
    run_threshold(&early);
}

fn run_threshold(p: &Params) {
    println!(
        "Сеть: {}. Атакующий — доля KawPoW. Выход через {} с, FTL {} с. Блоки {WARMUP}–{}, время реальное.",
        p.name,
        p.fallback_after,
        p.future_time_limit,
        WARMUP + BLOCKS
    );
    println!();
    println!(
        "{:>20} {:>9} {:>12} {:>10} {:>16} {:>16} {:>10}",
        "стратегия", "доля KP", "ср. блок, с", "запасных", "атакующ./сут", "его запасных", "выгода"
    );
    for share in [30, 50] {
        let mut honest_row = simulate(p, Strategy::Honest, share);
        // Скорость добычи атакующего при честной игре: блоков на секунду реального времени.
        let (base_n, base_t) = (u128::from(honest_row.attacker), honest_row.real_time as u128);
        for strat in [Strategy::Honest, Strategy::Early, Strategy::EarlyLow] {
            let o = if strat == Strategy::Honest { std::mem::take(&mut honest_row) } else { simulate(p, strat, share) };
            let per_day = o.per_day(o.attacker);
            // Выгода в промилле: (n / t) / (base_n / base_t) − 1, без округления до суток.
            let gain = (u128::from(o.attacker) * base_t * 1000 / (o.real_time as u128 * base_n)) as i64 - 1000;
            let tenths = o.real_time * 10 / BLOCKS as i64;
            let fb = o.fallback * 1000 / BLOCKS;
            println!(
                "{:>20} {:>8}% {:>10}.{} {:>8}.{}% {:>16} {:>16} {:>6}{}.{}%",
                strat.name(),
                share,
                tenths / 10,
                tenths % 10,
                fb / 10,
                fb % 10,
                per_day,
                o.attacker_fallback,
                if gain < 0 { "−" } else { "+" },
                gain.abs() / 10,
                gain.abs() % 10
            );
        }
    }
}

/// Самый ранний кандидат гонки: (реальное время с родителя, алгоритм, нашёл ли атакующий).
type Candidate = (i64, Algo, bool);

fn race(best: &mut Option<Candidate>, rng: &mut Rng, open: i64, hashrate: u128, d: u128, algo: Algo, attacker: bool) {
    if hashrate == 0 {
        return;
    }
    let cap = best.map_or(i64::MAX, |b| b.0 - open);
    if cap <= 0 {
        return;
    }
    if let Some(t) = solve_seconds_capped(rng, hashrate, d, cap) {
        let at = open + t;
        if best.is_none_or(|b| at < b.0) {
            *best = Some((at, algo, attacker));
        }
    }
}

fn simulate(p: &Params, strat: Strategy, share: u64) -> Outcome {
    let mut params = p.clone();
    params.initial_difficulty = [BASE_RX * p.block_time_secs as u128, BASE_KP * p.block_time_secs as u128];
    let f = params.fallback_after as i64;
    let ftl = params.future_time_limit as i64;
    let kp_attacker = BASE_KP * u128::from(share) / 100;
    let kp_honest = BASE_KP - kp_attacker;

    let mut rng = Rng(SEED);
    let mut stamps: Vec<u64> = vec![1_000_000];
    let mut reals: Vec<u64> = vec![1_000_000];
    let mut history: [Vec<LwmaSample>; 2] = [Vec::new(), Vec::new()];
    let mut out = Outcome::default();

    for h in 0..WARMUP + BLOCKS {
        let assigned = Algo::assigned(h + 1);
        let d = [
            next_difficulty(&params, Algo::RandomX, &history[0]),
            next_difficulty(&params, Algo::KawPow, &history[1]),
        ];
        let parent_ts = *stamps.last().expect("есть genesis");
        let parent_real = *reals.last().expect("есть genesis");
        // На сколько метка родителя ниже реального времени его находки.
        let understated = parent_real as i64 - parent_ts as i64;
        let honest_open = (f - understated).max(0);
        let attacker_open = if strat == Strategy::Honest { honest_open } else { (honest_open - ftl).max(0) };

        let mut best: Option<Candidate> = None;
        match assigned {
            Algo::KawPow => {
                race(&mut best, &mut rng, 0, BASE_KP, d[1], Algo::KawPow, false);
                if let Some(b) = best.as_mut() {
                    b.2 = rng.chance(share); // чей это блок KawPoW — по доле мощности
                }
                race(&mut best, &mut rng, honest_open, BASE_RX, d[0], Algo::RandomX, false);
            }
            Algo::RandomX => {
                race(&mut best, &mut rng, 0, BASE_RX, d[0], Algo::RandomX, false);
                race(&mut best, &mut rng, attacker_open, kp_attacker, d[1], Algo::KawPow, true);
                race(&mut best, &mut rng, honest_open, kp_honest, d[1], Algo::KawPow, false);
            }
        }
        let (elapsed_real, winner, by_attacker) = best.expect("при ровной мощности блок всегда находится");
        let now = parent_real + elapsed_real as u64;

        let mtp = median_time_past(&params, &stamps);
        let lowest = parent_ts.max(mtp) + 1;
        let is_fallback = winner != assigned;
        let ts = if by_attacker && strat != Strategy::Honest {
            if is_fallback {
                (parent_ts + f as u64).max(lowest)
            } else if strat == Strategy::EarlyLow {
                lowest
            } else {
                now.max(lowest)
            }
        } else if is_fallback {
            now.max(lowest).max(parent_ts + f as u64)
        } else {
            now.max(lowest)
        };
        check_timestamp(&params, ts, parent_ts, mtp, now).expect("сценарий нарушил правила меток");
        let elapsed = ts - parent_ts;
        check_algo(&params, assigned, winner, elapsed).expect("сценарий нарушил правило алгоритма");

        let gp = stamps.len().checked_sub(2).map(|i| ts - stamps[i]);
        let solvetime = lwma_solvetime(&params, assigned, winner, elapsed, gp);
        history[winner as usize].push(LwmaSample { solvetime, difficulty: d[winner as usize] });
        stamps.push(ts);
        reals.push(now);

        if h >= WARMUP {
            out.real_time += elapsed_real;
            out.fallback += u64::from(is_fallback);
            out.attacker += u64::from(by_attacker);
            out.attacker_fallback += u64::from(by_attacker && is_fallback);
        }
    }
    out
}
