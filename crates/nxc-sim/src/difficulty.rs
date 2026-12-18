//! Сценарии сложности LWMA (SPEC 3.3) с честными метками времени.
//!
//! Модель поиска блока — `model.rs`.

use nxc_consensus::Params;
use nxc_consensus::algo::{Algo, lwma_solvetime};
use nxc_consensus::lwma::{LwmaSample, next_difficulty, window_for};

use crate::model::{BASE_KP, BASE_RX, Rng, SEED, solve_seconds};

/// Хешрейт [RandomX, KawPoW] в H/s на высоте `h`.
type Hashrate = fn(u64) -> [u128; 2];

struct Scenario {
    name: &'static str,
    about: &'static str,
    blocks: u64,
    /// Строк в таблице: блоков на строку.
    segment: u64,
    hashrate: Hashrate,
}

const SCENARIOS: [Scenario; 6] = [
    Scenario {
        name: "ровно",
        about: "мощность не меняется",
        blocks: 100_000,
        segment: 10_000,
        hashrate: |_| [BASE_RX, BASE_KP],
    },
    Scenario {
        name: "скачок",
        about: "RandomX ×10 на блоках 2000–2499 (аренда мощности), потом обратно",
        blocks: 4_000,
        segment: 250,
        hashrate: |h| if (2000..2500).contains(&h) { [BASE_RX * 10, BASE_KP] } else { [BASE_RX, BASE_KP] },
    },
    Scenario {
        name: "уход",
        about: "с блока 2000 уходит 90% мощности KawPoW навсегда",
        blocks: 5_000,
        segment: 250,
        hashrate: |h| if h >= 2000 { [BASE_RX, BASE_KP / 10] } else { [BASE_RX, BASE_KP] },
    },
    Scenario {
        name: "старт",
        about: "реальная мощность в 100 раз выше стартовой сложности genesis",
        blocks: 500,
        segment: 25,
        hashrate: |_| [BASE_RX * 100, BASE_KP * 100],
    },
    Scenario {
        name: "старт ×10000",
        about: "реальная мощность в 10 000 раз выше стартовой сложности",
        blocks: 500,
        segment: 25,
        hashrate: |_| [BASE_RX * 10_000, BASE_KP * 10_000],
    },
    Scenario {
        name: "старт ×0.01",
        about: "стартовая сложность в 100 раз выше реальной мощности (genesis завышен)",
        blocks: 500,
        segment: 25,
        hashrate: |_| [BASE_RX / 100, BASE_KP / 100],
    },
];

#[derive(Default, Clone, Copy)]
struct Segment {
    blocks: u64,
    time: i64,
    by_algo: [(u64, i64); 2],
}

pub fn run(p: &Params) {
    println!("Сеть: {}, цель {} с на блок, окно LWMA {} блоков алгоритма", p.name, p.block_time_secs, p.lwma_window);
    let mut steady_avg = None;
    for sc in &SCENARIOS {
        let avg = run_scenario(p, sc);
        if sc.name == "ровно" {
            steady_avg = Some(avg);
        }
    }
    run_hopping(p);
    let avg = steady_avg.expect("сценарий «ровно» есть всегда");
    let t = p.block_time_secs as i64;
    assert!((t * 95 / 100..=t * 105 / 100).contains(&avg), "при ровной мощности среднее {avg} с вне 120 ± 5%");
}

/// Возвращает среднее время блока за весь сценарий.
fn run_scenario(p: &Params, sc: &Scenario) -> i64 {
    let mut params = p.clone();
    params.initial_difficulty = [BASE_RX * p.block_time_secs as u128, BASE_KP * p.block_time_secs as u128];

    let mut rng = Rng(SEED);
    let mut history: [Vec<LwmaSample>; 2] = [Vec::new(), Vec::new()];
    let mut seg = Segment::default();
    let mut total_time: i64 = 0;
    let mut slowest: i64 = 0;

    println!();
    println!("== {} — {} ==", sc.name, sc.about);
    println!("{:>11} {:>9} {:>10} {:>10} {:>16} {:>18}", "блоки", "сред., с", "RandomX, с", "KawPoW, с", "D RandomX", "D KawPoW");

    let mut prev_st: Option<u64> = None;
    let mut fast_blocks = 0u64;
    for h in 0..sc.blocks {
        let algo = Algo::assigned(h + 1);
        let a = algo as usize;
        let d = next_difficulty(&params, algo, &history[a]);
        fast_blocks += u64::from(window_for(&params, &history[a]) != params.lwma_window);
        let st = solve_seconds(&mut rng, (sc.hashrate)(h)[a], d);
        let gp = prev_st.map(|prev| prev + st as u64);
        let solvetime = lwma_solvetime(&params, algo, algo, st as u64, gp);
        prev_st = Some(st as u64);
        history[a].push(LwmaSample { solvetime, difficulty: d });

        total_time += st;
        slowest = slowest.max(st);
        seg.blocks += 1;
        seg.time += st;
        seg.by_algo[a].0 += 1;
        seg.by_algo[a].1 += st;

        if seg.blocks == sc.segment || h + 1 == sc.blocks {
            let avg = |(n, t): (u64, i64)| if n == 0 { 0 } else { t / n as i64 };
            println!(
                "{:>5}–{:<5} {:>9} {:>10} {:>10} {:>16} {:>18}",
                h + 1 - seg.blocks,
                h,
                avg((seg.blocks, seg.time)),
                avg(seg.by_algo[0]),
                avg(seg.by_algo[1]),
                next_difficulty(&params, Algo::RandomX, &history[0]),
                next_difficulty(&params, Algo::KawPow, &history[1]),
            );
            seg = Segment::default();
        }
    }
    let avg = total_time / sc.blocks as i64;
    let tenths = total_time * 10 / sc.blocks as i64;
    let fast = fast_blocks * 1000 / sc.blocks;
    println!(
        "Итого: среднее {}.{} с, самый долгий блок {slowest} с ({} мин), окно меньше {} — {}.{}% блоков",
        tenths / 10,
        tenths % 10,
        slowest / 60,
        p.lwma_window,
        fast / 10,
        fast % 10
    );
    avg
}

/// Прыгающий майнер: мощность RandomX ×2 к честной, включается, только пока сложность
/// RandomX не выше порога (`threshold_pct` от равновесной при одной честной мощности).
/// Выгода — его блоки на единицу мощности и времени против честных майнеров RandomX.
pub fn run_hopping(p: &Params) {
    const BLOCKS: u64 = 100_000;
    let base_d = BASE_RX * p.block_time_secs as u128;
    println!();
    println!("== прыгающий майнер — RandomX ×2 к честной, майнит, только пока сложность RandomX ≤ порога ==");
    println!("{:>10} {:>11} {:>11} {:>10} {:>14} {:>9}", "порог", "ср. блок, с", "RandomX, с", "KawPoW, с", "он майнит, %", "выгода");
    for threshold_pct in [100u128, 120, 150, 200] {
        let mut params = p.clone();
        params.initial_difficulty = [base_d, BASE_KP * p.block_time_secs as u128];
        let mut rng = Rng(SEED);
        let mut history: [Vec<LwmaSample>; 2] = [Vec::new(), Vec::new()];
        let mut prev_st: Option<u64> = None;
        let (mut total, mut by_algo) = (0i64, [0i64; 2]);
        // Время поиска блоков RandomX: всё и то, когда майнил прыгающий.
        let (mut rx_time, mut hop_time) = (0i64, 0i64);
        let (mut hop_blocks, mut honest_blocks) = (0u64, 0u64);
        let hopper = BASE_RX * 2;
        for h in 0..BLOCKS {
            let algo = Algo::assigned(h + 1);
            let a = algo as usize;
            let d = next_difficulty(&params, algo, &history[a]);
            let active = algo == Algo::RandomX && d * 100 <= base_d * threshold_pct;
            let hr = if algo == Algo::RandomX { BASE_RX + if active { hopper } else { 0 } } else { BASE_KP };
            let st = solve_seconds(&mut rng, hr, d);
            if algo == Algo::RandomX {
                rx_time += st;
                if active {
                    hop_time += st;
                    // Чей блок — по доле мощности (2 из 3).
                    if rng.next() % 3 < 2 { hop_blocks += 1 } else { honest_blocks += 1 }
                } else {
                    honest_blocks += 1;
                }
            }
            let gp = prev_st.map(|prev| prev + st as u64);
            let solvetime = lwma_solvetime(&params, algo, algo, st as u64, gp);
            prev_st = Some(st as u64);
            history[a].push(LwmaSample { solvetime, difficulty: d });
            total += st;
            by_algo[a] += st;
        }
        // Блоков на H/s·с (×10^15): прыгающий против честного; выгода в промилле.
        let hop_rate = u128::from(hop_blocks) * 1_000_000_000_000_000 / (hopper * hop_time.max(1) as u128).max(1);
        let honest_rate = u128::from(honest_blocks) * 1_000_000_000_000_000 / (BASE_RX * rx_time as u128);
        let gain = (hop_rate * 1000 / honest_rate.max(1)) as i64 - 1000;
        let t = |x: i64| format!("{}.{}", x / 10, x % 10);
        let half = BLOCKS as i64 / 2;
        println!(
            "{:>9}% {:>11} {:>11} {:>10} {:>13}% {:>5}{}.{}%",
            threshold_pct,
            t(total * 10 / BLOCKS as i64),
            t(by_algo[0] * 10 / half),
            t(by_algo[1] * 10 / half),
            hop_time * 100 / rx_time,
            if gain < 0 { "−" } else { "+" },
            gain.abs() / 10,
            gain.abs() % 10
        );
    }
}
