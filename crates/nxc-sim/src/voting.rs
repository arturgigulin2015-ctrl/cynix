//! Голосование в живой модели (SPEC 12, TEST_PLAN этап 1, п. 7).
//!
//! Каждый блок голосует «за» с вероятностью, равной доле мощности сторонников.
//! Доля сторонников меняется по окнам (люди постепенно обновляют программу).
//! Майнеры, которые не обновились, голосуют «против» — бит не ставят.
//! Состояние предложения считает консенсус (`versionbits::state_at_window`).
//!
//! Что смотрим: проходит ли предложение, через сколько дней включается, и как часто
//! исход окна решали несколько последних блоков — там короткая реорганизация может
//! временно поменять решение у части узлов.

use nxc_consensus::Params;
use nxc_consensus::versionbits::{Deployment, DeploymentState, state_at_window};

use crate::model::{Rng, SEED};

/// Прогонов на сценарий.
const RUNS: u64 = 200;
/// «На грани»: исход окна решали не больше стольких блоков (обычная глубина гонки).
const CLOSE_BLOCKS: u64 = 6;

struct Scenario {
    name: &'static str,
    /// Доля «за» в первом окне голосования и через `ramp` окон, ‰.
    from: u64,
    to: u64,
    ramp: u64,
}

const SCENARIOS: [Scenario; 10] = [
    Scenario { name: "сразу 95% за", from: 950, to: 950, ramp: 0 },
    Scenario { name: "рост 0 → 95% за 6 окон", from: 0, to: 950, ramp: 6 },
    Scenario { name: "рост 60 → 92% за 30 окон", from: 600, to: 920, ramp: 30 },
    Scenario { name: "91% за", from: 910, to: 910, ramp: 0 },
    Scenario { name: "90% за (ровно порог)", from: 900, to: 900, ramp: 0 },
    Scenario { name: "89.5% за", from: 895, to: 895, ramp: 0 },
    Scenario { name: "89% за", from: 890, to: 890, ramp: 0 },
    Scenario { name: "88% (12% не обновились)", from: 880, to: 880, ramp: 0 },
    Scenario { name: "85% за", from: 850, to: 850, ramp: 0 },
    Scenario { name: "50% за", from: 500, to: 500, ramp: 0 },
];

pub fn run(p: &Params) {
    let window_days = p.vote_window * p.block_time_secs / 86_400;
    let start_height = 2 * p.vote_window;
    let dep = Deployment { name: "sim", bit: 0, start_height, timeout_height: start_height + p.blocks_per_year() };
    let lock_blocks = p.vote_lock_in_windows * p.vote_window;

    println!(
        "Сеть: {}. Окно {} блоков (~{window_days} сут.), порог {} блоков ({}%), ожидание {} окна. {RUNS} прогонов на сценарий.",
        p.name,
        p.vote_window,
        p.vote_threshold,
        p.vote_threshold * 100 / p.vote_window,
        p.vote_lock_in_windows
    );
    println!("«прошло» — в скольких прогонах из 100 правило включилось. «дней» — от начала голосования до включения (середина).");
    println!("«на грани» — в скольких прогонах из 100 хотя бы одно окно решили ≤{CLOSE_BLOCKS} последних блоков.");
    println!();
    println!("{:>28} {:>9} {:>8} {:>10}", "сценарий", "прошло", "дней", "на грани");

    let mut always = None; // самая низкая постоянная поддержка, при которой проходит ≥ 95% прогонов
    let mut never = None; // самая высокая, при которой проходит ≤ 5%
    for sc in &SCENARIOS {
        let (mut passed, mut close_runs) = (0u64, 0u64);
        let mut days = Vec::new();
        for run in 0..RUNS {
            let mut rng = Rng(SEED ^ (run << 20) ^ (sc.from << 8) ^ sc.to);
            let r = one_run(p, &dep, sc, &mut rng);
            if let Some(w) = r.active_after_windows {
                passed += 1;
                days.push(w * p.vote_window * p.block_time_secs / 86_400);
            }
            close_runs += u64::from(r.close);
        }
        days.sort_unstable();
        let median = days.get(days.len() / 2).map_or("—".to_string(), u64::to_string);
        let passed_pct = passed * 100 / RUNS;
        println!("{:>28} {:>8}% {:>8} {:>9}%", sc.name, passed_pct, median, close_runs * 100 / RUNS);
        if sc.ramp == 0 {
            if passed_pct >= 95 {
                always = Some(always.map_or(sc.from, |a: u64| a.min(sc.from)));
            }
            if passed_pct <= 5 {
                never = Some(never.map_or(sc.from, |n: u64| n.max(sc.from)));
            }
        }
    }

    println!();
    if let Some(a) = always {
        println!("ИТОГ: при поддержке {}% и выше правило включается почти всегда (≥95% прогонов).", permille(a));
    }
    if let Some(n) = never {
        println!(
            "ИТОГ: при {}% и ниже почти никогда — {}% майнеров, которые не обновились или против, блокируют изменение.",
            permille(n),
            permille(1000 - n)
        );
    }
    let split_free = lock_blocks > p.max_reorg_depth;
    println!(
        "ИТОГ: раскола на границе окна {}: от решения до включения {lock_blocks} блоков, а узел сам не переключается глубже {} блоков; решение после реорганизации пересчитывается из цепи.",
        if split_free { "нет" } else { "ВОЗМОЖЕН" },
        p.max_reorg_depth
    );
}

struct RunResult {
    /// Через сколько окон от начала голосования правило стало обязательным.
    active_after_windows: Option<u64>,
    /// Хотя бы одно окно решили не больше `CLOSE_BLOCKS` блоков.
    close: bool,
}

fn one_run(p: &Params, dep: &Deployment, sc: &Scenario, rng: &mut Rng) -> RunResult {
    let first = dep.start_height / p.vote_window;
    let mut counts: Vec<u64> = Vec::new();
    let mut close = false;
    for w in 0.. {
        let state = state_at_window(p, dep, w, |x| counts[x as usize]);
        match state {
            DeploymentState::Active => return RunResult { active_after_windows: Some(w - first), close },
            DeploymentState::Failed => return RunResult { active_after_windows: None, close },
            _ => {}
        }
        let support = if state == DeploymentState::Started { support(sc, w - first) } else { 0 };
        let yes = (0..p.vote_window).filter(|_| rng.next() % 1000 < support).count() as u64;
        if state == DeploymentState::Started && yes.abs_diff(p.vote_threshold) <= CLOSE_BLOCKS {
            close = true;
        }
        counts.push(yes);
    }
    unreachable!("голосование всегда заканчивается ACTIVE или FAILED")
}

/// Доля «за» в окне `k` от начала голосования, ‰.
fn support(sc: &Scenario, k: u64) -> u64 {
    if sc.ramp == 0 || k >= sc.ramp {
        return sc.to;
    }
    if sc.to >= sc.from { sc.from + (sc.to - sc.from) * k / sc.ramp } else { sc.from - (sc.from - sc.to) * k / sc.ramp }
}

fn permille(v: u64) -> String {
    if v.is_multiple_of(10) { (v / 10).to_string() } else { format!("{}.{}", v / 10, v % 10) }
}
