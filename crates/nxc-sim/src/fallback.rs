//! «Запасной выход» (SPEC 3.2, J-011): что будет, если майнеры одного алгоритма уйдут.
//!
//! Каждый блок — гонка: майнеры назначенного алгоритма ищут блок сразу, майнеры
//! второго — только после открытия выхода (`fallback_after` с метки родителя).
//! Метки честные (реальное время). Проверка алгоритма и время для LWMA — из консенсуса.

use nxc_consensus::Params;
use nxc_consensus::algo::{Algo, check_algo, lwma_solvetime};
use nxc_consensus::lwma::{LwmaSample, next_difficulty};

use crate::model::{BASE_KP, BASE_RX, Rng, SEED, solve_seconds_capped};

/// Блок дольше суток — считаем, что сеть встала.
const STALL: i64 = 86_400;

/// Порог выхода в секундах; `None` — выхода нет (как было до J-011).
const VARIANTS: [Option<u64>; 3] = [None, Some(720), Some(1_200)];

struct Phase {
    name: &'static str,
    from: u64,
    to: u64,
}

struct Scenario {
    name: &'static str,
    hashrate: fn(u64) -> [u128; 2],
    phases: &'static [Phase],
}

const SCENARIOS: [Scenario; 3] = [
    Scenario {
        name: "ровно — мощность не меняется",
        hashrate: |_| [BASE_RX, BASE_KP],
        phases: &[Phase { name: "всё время", from: 2_000, to: 42_000 }],
    },
    Scenario {
        name: "уход — все майнеры RandomX уходят на блоке 2000 и возвращаются на 8000",
        hashrate: |h| if (2_000..8_000).contains(&h) { [0, BASE_KP] } else { [BASE_RX, BASE_KP] },
        phases: &[
            Phase { name: "до ухода", from: 1_000, to: 2_000 },
            Phase { name: "без RandomX", from: 2_000, to: 8_000 },
            Phase { name: "первые 500 после", from: 8_000, to: 8_500 },
            Phase { name: "дальше", from: 8_500, to: 12_000 },
        ],
    },
    Scenario {
        name: "спад — уходит 90% RandomX на блоке 2000 навсегда",
        hashrate: |h| if h >= 2_000 { [BASE_RX / 10, BASE_KP] } else { [BASE_RX, BASE_KP] },
        phases: &[
            Phase { name: "первые 500 после", from: 2_000, to: 2_500 },
            Phase { name: "дальше", from: 2_500, to: 8_000 },
        ],
    },
];

#[derive(Default, Clone, Copy)]
struct Stats {
    blocks: u64,
    time: i64,
    fallback: u64,
    slowest: i64,
}

pub fn run(p: &Params) {
    println!("Сеть: {}. Метки честные. «Запасных» — блоков, найденных не назначенным алгоритмом.", p.name);
    for sc in &SCENARIOS {
        println!();
        println!("== {} ==", sc.name);
        println!("{:>14} {:>18} {:>12} {:>10} {:>13}", "выход", "отрезок", "ср. блок, с", "запасных", "самый долгий");
        for v in VARIANTS {
            let label = match v {
                None => "нет".to_string(),
                Some(s) => format!("{} мин", s / 60),
            };
            match simulate(p, sc, v) {
                Ok(stats) => {
                    for (ph, st) in sc.phases.iter().zip(stats) {
                        let tenths = (st.time * 10).checked_div(st.blocks as i64).unwrap_or(0);
                        let share = (st.fallback * 1000).checked_div(st.blocks).unwrap_or(0);
                        println!(
                            "{:>14} {:>18} {:>10}.{} {:>8}.{}% {:>9} мин",
                            label,
                            ph.name,
                            tenths / 10,
                            tenths % 10,
                            share / 10,
                            share % 10,
                            st.slowest / 60
                        );
                    }
                }
                Err(h) => println!("{label:>14}   СЕТЬ ВСТАЛА на блоке {h}: блок не найден за сутки"),
            }
        }
    }
}

/// Статистика по отрезкам сценария или высота, на которой сеть встала.
fn simulate(p: &Params, sc: &Scenario, fallback: Option<u64>) -> Result<Vec<Stats>, u64> {
    let mut params = p.clone();
    params.initial_difficulty = [BASE_RX * p.block_time_secs as u128, BASE_KP * p.block_time_secs as u128];
    params.fallback_after = fallback.unwrap_or(u64::MAX);

    let mut rng = Rng(SEED);
    let mut history: [Vec<LwmaSample>; 2] = [Vec::new(), Vec::new()];
    let mut stats = vec![Stats::default(); sc.phases.len()];
    let end = sc.phases.iter().map(|ph| ph.to).max().unwrap_or(0);
    let mut prev_elapsed: Option<u64> = None;

    for h in 0..end {
        let assigned = Algo::assigned(h + 1);
        let other = if assigned == Algo::RandomX { Algo::KawPow } else { Algo::RandomX };
        let hr = (sc.hashrate)(h);
        let diff = |a: Algo, hist: &[Vec<LwmaSample>; 2]| next_difficulty(&params, a, &hist[a as usize]);
        let (d_assigned, d_other) = (diff(assigned, &history), diff(other, &history));

        let search = |rng: &mut Rng, a: Algo, d: u128, cap: i64| {
            if hr[a as usize] == 0 { None } else { solve_seconds_capped(rng, hr[a as usize], d, cap) }
        };
        let t_assigned = search(&mut rng, assigned, d_assigned, STALL);
        let t_other = fallback.and_then(|f| {
            let f = f as i64;
            search(&mut rng, other, d_other, STALL - f).map(|t| f + t)
        });

        let (winner, elapsed, d) = match (t_assigned, t_other) {
            (Some(a), Some(o)) if o < a => (other, o, d_other),
            (Some(a), _) => (assigned, a, d_assigned),
            (None, Some(o)) => (other, o, d_other),
            (None, None) => return Err(h),
        };
        check_algo(&params, assigned, winner, elapsed as u64).expect("сценарий нарушил правило алгоритма");
        let gp = prev_elapsed.map(|e| e + elapsed as u64);
        let solvetime = lwma_solvetime(&params, assigned, winner, elapsed as u64, gp);
        prev_elapsed = Some(elapsed as u64);
        history[winner as usize].push(LwmaSample { solvetime, difficulty: d });

        for (ph, st) in sc.phases.iter().zip(stats.iter_mut()) {
            if (ph.from..ph.to).contains(&h) {
                st.blocks += 1;
                st.time += elapsed;
                st.fallback += u64::from(winner != assigned);
                st.slowest = st.slowest.max(elapsed);
            }
        }
    }
    Ok(stats)
}
