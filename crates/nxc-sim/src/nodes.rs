//! Залог и пул узлов (SPEC 4.2, 4.3, TEST_PLAN этап 1, п. 8).
//!
//! Каждый блок 12% награды копится в `node_pool`. В конце эпохи узлов пул делится
//! поровну между узлами (`split::node_epoch_payout`); если узлов нет — переходит дальше.
//! Залог узла — `bond::node_bond` от награды в момент регистрации.
//! Число узлов задаёт сценарий; все узлы отвечают на проверки (ленивые и обманщики —
//! этап 3, когда появится сеть). Комиссий и сжигания здесь нет — только эмиссия.
//!
//! Что смотрим: сколько получает один узел, какой доход на залог, что будет, если узлов
//! долго нет, и выгодно ли одному человеку держать много узлов.

use nxc_consensus::bond::node_bond;
use nxc_consensus::emission::{block_reward, epoch_reward, is_reward_epoch_start};
use nxc_consensus::split::{node_epoch_payout, split_block_reward};
use nxc_consensus::{COIN, Params};

const YEARS: u64 = 30;
const REPORT_YEARS: [u64; 7] = [1, 2, 3, 5, 10, 20, 30];
/// Доход на залог, при котором держать узел уже не «очень выгодно», %/год.
const FAIR_YIELD_PERCENT: u64 = 10;
/// Честных узлов в проверке «один человек — много узлов».
const SYBIL_HONEST: u64 = 100;
const SYBIL_COUNTS: [u64; 5] = [1, 10, 100, 1_000, 10_000];

struct Scenario {
    name: &'static str,
    /// Узлов с принятым ответом в день `d` от запуска сети.
    nodes: fn(u64) -> u64,
}

const SCENARIOS: [Scenario; 5] = [
    Scenario { name: "100 узлов всё время", nodes: |_| 100 },
    Scenario { name: "1 000 узлов всё время", nodes: |_| 1_000 },
    Scenario { name: "рост 10 → 10 000 узлов за 10 лет", nodes: |d| 10 + 9_990 * d.min(3_650) / 3_650 },
    Scenario { name: "первые 30 дней узлов нет, затем 100", nodes: |d| if d < 30 { 0 } else { 100 } },
    Scenario {
        name: "1 000 узлов; на 5-м году все ушли на полгода; вернулись 50",
        nodes: |d| match d {
            0..1_460 => 1_000,
            1_460..1_642 => 0,
            _ => 50,
        },
    },
];

pub fn run(p: &Params) {
    let day_blocks = 86_400 / p.block_time_secs;
    println!(
        "Сеть: {}. Узлам {}% награды, эпоха узлов {} блоков (~{} ч). Залог = max({} × награда, {} NXC).",
        p.name,
        p.reward_node_percent,
        p.node_epoch,
        p.node_epoch * p.block_time_secs / 3_600,
        p.bond_reward_multiple,
        p.min_bond / COIN
    );
    println!("«узлу за год» — сколько получил один узел, который был весь год. «доход» — это же в % от залога,");
    println!("который узел внёс бы в начале года (100% — за год вернул залог один раз).");
    println!("Комиссий и сжигания здесь нет, поэтому к ~29-му году лимит достигнут и награды нет (с комиссиями — `supply`).");

    let mut first_year_yield_1000 = None;
    let mut jackpot = None;
    for (i, sc) in SCENARIOS.iter().enumerate() {
        println!();
        println!("== {} ==", sc.name);
        println!(
            "{:>4} {:>12} {:>11} {:>8} {:>15} {:>13} {:>16}",
            "год", "награда/блок", "залог", "узлов", "узлу за год", "доход, %/г", "лежит в пуле"
        );
        let r = simulate(p, sc, day_blocks);
        if i == 1 {
            first_year_yield_1000 = r.first_year_yield;
        }
        if i == 3 {
            jackpot = Some((r.max_epoch_each, r.normal_epoch_each));
        }
    }

    println!();
    let s = sybil(p);
    println!();
    compare_bonds(p);
    println!();
    free_vs_bonded(p);

    println!();
    if let Some(y) = first_year_yield_1000 {
        println!("ИТОГ: залог {} × награда; при 1 000 узлах в первый год узел получает {y}% от залога за год.", p.bond_reward_multiple);
    }
    println!(
        "ИТОГ: чтобы доход упал до {FAIR_YIELD_PERCENT}% в год, в первый год нужно ~{} узлов, на 10-м — ~{}.",
        s.fair_nodes_y1, s.fair_nodes_y10
    );
    println!(
        "ИТОГ: человек с {} узлами среди {SYBIL_HONEST} честных забирает {}% пула, но его залог — {}% всех монет к концу 1-го года.",
        SYBIL_COUNTS[3], s.whale_share_percent, permille(s.whale_coins_percent)
    );
    if let Some((max, normal)) = jackpot {
        println!(
            "ИТОГ: пул без узлов копится и не теряется: после 30 дней без узлов первые узлы получили по {} NXC за эпоху (обычно {} NXC).",
            nxc(max),
            nxc(normal)
        );
    }
}

struct Summary {
    first_year_yield: Option<u64>,
    max_epoch_each: u64,
    normal_epoch_each: u64,
}

fn simulate(p: &Params, sc: &Scenario, day_blocks: u64) -> Summary {
    let year_blocks = p.blocks_per_year();
    let (mut circ, mut epoch, mut pool) = (0u64, 0u64, 0u64);
    let (mut year_each, mut year_start_bond, mut year_start_reward) = (0u64, 0u64, 0u64);
    let mut s = Summary { first_year_yield: None, max_epoch_each: 0, normal_epoch_each: 0 };

    for h in 0..YEARS * year_blocks {
        if is_reward_epoch_start(p, h) {
            epoch = epoch_reward(p, circ);
        }
        let reward = block_reward(p, epoch, circ);
        if h % year_blocks == 0 {
            year_start_reward = reward;
            year_start_bond = node_bond(p, reward);
        }
        let r = split_block_reward(p, reward);
        circ += r.minted();
        pool += r.node_pool;

        if (h + 1) % p.node_epoch == 0 {
            let nodes = (sc.nodes)(h / day_blocks);
            let (each, rest) = node_epoch_payout(pool, nodes);
            pool = rest;
            year_each += each;
            s.max_epoch_each = s.max_epoch_each.max(each);
            if h / day_blocks == 60 {
                s.normal_epoch_each = each;
            }
        }

        if (h + 1) % year_blocks == 0 {
            let year = (h + 1) / year_blocks;
            let yield_pct = year_each * 100 / year_start_bond.max(1);
            if year == 1 {
                s.first_year_yield = Some(yield_pct);
            }
            if REPORT_YEARS.contains(&year) {
                println!(
                    "{:>4} {:>12} {:>11} {:>8} {:>15} {:>12}% {:>16}",
                    year,
                    nxc(year_start_reward),
                    nxc(year_start_bond),
                    (sc.nodes)(h / day_blocks),
                    nxc(year_each),
                    yield_pct,
                    nxc(pool)
                );
            }
            year_each = 0;
        }
    }
    s
}

struct SybilSummary {
    fair_nodes_y1: u64,
    fair_nodes_y10: u64,
    whale_share_percent: u64,
    /// Залог человека с `SYBIL_COUNTS[3]` узлами, ‰ монет в обращении к концу 1-го года.
    whale_coins_percent: u64,
}

/// Итоги года `year` (с нуля): награда на первом блоке, пул узлов за год, монет в конце.
struct YearTotals {
    reward_start: u64,
    pool: u64,
    circ_end: u64,
}

fn year_totals(p: &Params, year: u64) -> YearTotals {
    let year_blocks = p.blocks_per_year();
    let (mut circ, mut epoch) = (0u64, 0u64);
    let mut t = YearTotals { reward_start: 0, pool: 0, circ_end: 0 };
    for h in 0..(year + 1) * year_blocks {
        if is_reward_epoch_start(p, h) {
            epoch = epoch_reward(p, circ);
        }
        let reward = block_reward(p, epoch, circ);
        if h == year * year_blocks {
            t.reward_start = reward;
        }
        let r = split_block_reward(p, reward);
        circ += r.minted();
        if h >= year * year_blocks {
            t.pool += r.node_pool;
        }
    }
    t.circ_end = circ;
    t
}

fn fair_nodes(t: &YearTotals, bond: u64) -> u64 {
    t.pool * 100 / (FAIR_YIELD_PERCENT * bond.max(1))
}

/// Один человек регистрирует `k` узлов среди честных. Пул — как в первый год.
fn sybil(p: &Params) -> SybilSummary {
    let (y1, y10) = (year_totals(p, 0), year_totals(p, 9));
    let (bond_y1, bond_y10) = (node_bond(p, y1.reward_start), node_bond(p, y10.reward_start));
    let epochs = p.blocks_per_year() / p.node_epoch;
    let pool_epoch = y1.pool / epochs;

    println!(
        "== Один человек — много узлов (первый год, {SYBIL_HONEST} честных узлов, пул за эпоху {} NXC, залог {} NXC) ==",
        nxc(pool_epoch),
        nxc(bond_y1)
    );
    println!("«% всех монет» — его залог от всех монет в обращении к концу первого года.");
    println!(
        "{:>8} {:>10} {:>15} {:>16} {:>12} {:>13} {:>16}",
        "его узлов", "доля пула", "ему в сутки", "его залог", "% всех монет", "доход, %/г", "проверки/сутки"
    );
    let (mut whale_share_percent, mut whale_coins_percent) = (0, 0);
    for k in SYBIL_COUNTS {
        let (each, _) = node_epoch_payout(pool_epoch, SYBIL_HONEST + k);
        let share = k * 100 / (SYBIL_HONEST + k);
        let coins = u128::from(bond_y1) * u128::from(k) * 1_000 / u128::from(y1.circ_end.max(1));
        if k == SYBIL_COUNTS[3] {
            whale_share_percent = share;
            whale_coins_percent = coins as u64; // ‰
        }
        let per_day = each * k * (86_400 / p.block_time_secs) / p.node_epoch;
        println!(
            "{:>8} {:>9}% {:>15} {:>16} {:>11}% {:>12}% {:>16}",
            k,
            share,
            nxc(per_day),
            nxc(bond_y1.saturating_mul(k)),
            permille(coins as u64),
            each * epochs * 100 / bond_y1,
            nxc4(p.min_fee * k * (86_400 / p.block_time_secs) / p.node_epoch)
        );
    }
    println!("Ответить на проверку может один сервер за все узлы сразу: история цепи у них одна.");
    println!("Больше 100% всех монет — столько узлов одному человеку не поставить.");
    SybilSummary {
        fair_nodes_y1: fair_nodes(&y1, bond_y1),
        fair_nodes_y10: fair_nodes(&y10, bond_y10),
        whale_share_percent,
        whale_coins_percent,
    }
}

/// Множители залога для сравнения (J-025). Текущий — из параметров сети.
const BOND_MULTIPLES: [u64; 7] = [2, 10, 20, 50, 100, 200, 500];

/// Сравнение вариантов залога: сколько узлов будет при обычном доходе и сколько стоит много узлов.
fn compare_bonds(p: &Params) {
    let (y1, y10) = (year_totals(p, 0), year_totals(p, 9));
    println!("== Варианты залога (залог = множитель × награда за блок) ==");
    println!("«узлов при 10%/20%» — столько узлов наберётся, пока доход не упадёт до 10% / 20% в год (так бывает в жизни).");
    println!("«блоков майнеру» — сколько блоков нужно найти, чтобы собрать залог. «1000 узлов» — их залог, % всех монет за 1-й год.");
    println!(
        "{:>10} {:>14} {:>13} {:>13} {:>13} {:>14} {:>12}",
        "множитель", "залог, старт", "узлов 10%", "узлов 20%", "на 10-м году", "блоков майнеру", "1000 узлов"
    );
    for m in BOND_MULTIPLES {
        let q = Params { bond_reward_multiple: m, ..p.clone() };
        let (b1, b10) = (node_bond(&q, y1.reward_start), node_bond(&q, y10.reward_start));
        let miner = split_block_reward(p, y1.reward_start).miner.max(1);
        let thousand = u128::from(b1) * 1_000 * 1_000 / u128::from(y1.circ_end.max(1));
        println!(
            "{:>10} {:>14} {:>13} {:>13} {:>13} {:>14} {:>11}%{}",
            m,
            nxc(b1),
            fair_nodes(&y1, b1),
            fair_nodes(&y1, b1) / 2,
            fair_nodes(&y10, b10),
            b1.div_ceil(miner),
            permille(thousand as u64),
            if m == p.bond_reward_multiple { "  ← сейчас" } else { "" }
        );
    }
}

/// Два котла (J-118): узлам с залогом — 100% − `node_free_share_percent`, бесплатным — доля.
/// Пул — как в первый год. «Фальшивые»: один человек запускает F бесплатных узлов среди 100
/// честных бесплатных; каждый ответ на проверку стоит минимальную комиссию.
fn free_vs_bonded(p: &Params) {
    let t = year_totals(p, 0);
    let epochs = p.blocks_per_year() / p.node_epoch;
    let day_pool = t.pool / epochs.max(1);
    let free_pool = day_pool * p.node_free_share_percent / 100;
    let bonded_pool = day_pool - free_pool;
    let bond = node_bond(p, t.reward_start);
    let fee = p.min_fee * 3; // ответ на проверку ~300 байт — ~3 минимальные комиссии
    println!("== Бесплатные узлы и узлы с залогом (J-118), пул первого года: {} NXC в сутки ==", nxc(day_pool));
    println!("{:>14} {:>14} {:>18} {:>12} {:>20}", "с залогом", "бесплатных", "с залогом — в сутки", "доход, %/г", "бесплатному — в сутки");
    for (b, f) in [(100u64, 100u64), (1_000, 1_000), (1_000, 10_000), (3_000, 1_000)] {
        let each_b = bonded_pool / b;
        let each_f = free_pool / f;
        let y = u128::from(each_b) * u128::from(epochs) * 100 / u128::from(bond.max(1));
        println!("{b:>14} {f:>14} {:>18} {:>12} {:>20}", nxc4(each_b), y, nxc4(each_f.saturating_sub(fee)));
    }
    println!("Фальшивые бесплатные узлы одного человека среди 100 честных бесплатных:");
    println!("{:>10} {:>18} {:>18} {:>22}", "фальшивых", "получит в сутки", "комиссии в сутки", "узлам с залогом — без изменений");
    for fake in [100u64, 1_000, 10_000, 100_000] {
        let got = free_pool * fake / (fake + 100);
        println!("{fake:>10} {:>18} {:>18} {:>22}", nxc4(got), nxc4(fee * fake), "да");
    }
    println!("ИТОГ: узлы с залогом получают {}% пула при любом числе бесплатных; фальшивые бесплатные делят только {}%.", 100 - p.node_free_share_percent, p.node_free_share_percent);
}

fn nxc(atoms: u64) -> String {
    let cents = atoms / (COIN / 100);
    format!("{}.{:02}", cents / 100, cents % 100)
}

fn nxc4(atoms: u64) -> String {
    let units = atoms / (COIN / 10_000);
    format!("{}.{:04}", units / 10_000, units % 10_000)
}

fn permille(v: u64) -> String {
    format!("{}.{}", v / 10, v % 10)
}
