//! Эгоистичный майнинг (TEST_PLAN, этап 1, п. 5).
//!
//! Майнер прячет найденные блоки и строит тайную ветку. Когда честные находят блок,
//! он выкладывает свои так, чтобы выбросить честный блок (стратегия Eyal–Sirer):
//! - тайная ветка на 1 впереди, честные догнали → выкладывает свой блок, ничья;
//! - на 2 впереди, честные нашли блок → выкладывает всё, его ветка длиннее;
//! - больше чем на 2 → продолжает прятать.
//!
//! При ничьей часть честных `γ` майнит на его блоке (насколько быстро его блок
//! разлетается по сети).
//!
//! Алгоритм назначается по высоте (SPEC 2.1), второй алгоритм может найти блок через
//! запасной выход (SPEC 3.2). Сложность постоянная: в долгую LWMA подстраивается под
//! выброшенные блоки, поэтому важна **доля** блоков в итоговой цепи, а не их число.
//! Выгода считается против той же мощности при честной игре.

use nxc_consensus::Params;
use nxc_consensus::algo::Algo;

use crate::model::{Rng, SEED};

/// Блоков в итоговой цепи на один прогон.
const BLOCKS: u64 = 100_000;
/// Выгодно, если доля блоков выше честной хотя бы на столько промилле (0.5 п.п.).
const MARGIN_PERMILLE: u64 = 5;

/// Доли мощности атакующего, % каждого алгоритма.
const SHARES: [u64; 8] = [10, 20, 25, 30, 33, 36, 40, 45];
/// γ, %: какая часть честных при ничьей майнит на блоке атакующего.
const GAMMAS: [u64; 3] = [0, 50, 100];
/// Атакующий только с одним алгоритмом или с перекосом: [RandomX %, KawPoW %].
const LOPSIDED: [(&str, [u64; 2]); 3] =
    [("только KawPoW 50%", [0, 50]), ("только KawPoW 90%", [0, 90]), ("RandomX 45% + KawPoW 20%", [45, 20])];

#[derive(Clone, Copy, PartialEq)]
enum Strategy {
    Honest,
    Selfish,
}

struct Outcome {
    /// Доля блоков атакующего в итоговой цепи, ‰.
    share: u64,
    /// Честных блоков выброшено, ‰ от найденных честными.
    orphaned: u64,
}

pub fn run(p: &Params) {
    println!("Сеть: {}. Эгоистичный майнинг: {BLOCKS} блоков в итоговой цепи на прогон.", p.name);
    println!("«честно» / «прячет» — доля блоков атакующего в цепи при честной игре и при стратегии пряток.");
    println!("γ — какая часть честных при ничьей продолжает его блок (0% — его блок всегда доходит позже, 100% — всегда раньше).");
    println!("«выброшено» — сколько найденных честными блоков пропало зря. Выгодно — если «прячет» выше «честно» на 0.5 п.п.");
    println!();
    println!("{:>26} {:>5} {:>9} {:>9} {:>11} {:>10}", "атакующий", "γ", "честно", "прячет", "выброшено", "вывод");

    let mut first_profitable = [None; GAMMAS.len()];
    for share in SHARES {
        let pct = [share, share];
        let honest = simulate(p, pct, 0, Strategy::Honest);
        for (gi, gamma) in GAMMAS.into_iter().enumerate() {
            let s = simulate(p, pct, gamma, Strategy::Selfish);
            let good = s.share >= honest.share + MARGIN_PERMILLE;
            if good && first_profitable[gi].is_none() {
                first_profitable[gi] = Some(share);
            }
            row(&format!("оба алгоритма {share}%"), gamma, &honest, &s, good);
        }
    }
    println!();
    let mut lopsided_good = 0;
    for (name, pct) in LOPSIDED {
        let honest = simulate(p, pct, 0, Strategy::Honest);
        for gamma in GAMMAS {
            let s = simulate(p, pct, gamma, Strategy::Selfish);
            let good = s.share >= honest.share + MARGIN_PERMILLE;
            lopsided_good += u64::from(good);
            row(name, gamma, &honest, &s, good);
        }
    }

    println!();
    for (gi, gamma) in GAMMAS.into_iter().enumerate() {
        match first_profitable[gi] {
            Some(s) => println!("ИТОГ: γ = {gamma}% — прятать блоки выгодно с {s}% мощности обоих алгоритмов."),
            None => println!("ИТОГ: γ = {gamma}% — прятать блоки невыгодно ни при какой проверенной доле (до 45%)."),
        }
    }
    println!(
        "ИТОГ: с одним алгоритмом или с перекосом выгодно в {lopsided_good} из {} случаев.",
        LOPSIDED.len() * GAMMAS.len()
    );
}

fn row(name: &str, gamma: u64, honest: &Outcome, s: &Outcome, good: bool) {
    println!(
        "{:>26} {:>4}% {:>8}% {:>8}% {:>10}% {:>10}",
        name,
        gamma,
        permille(honest.share),
        permille(s.share),
        permille(s.orphaned),
        if good { "ВЫГОДНО" } else { "невыгодно" }
    );
}

fn permille(v: u64) -> String {
    format!("{}.{}", v / 10, v % 10)
}

/// Вероятность найти блок за секунду в 64-битной шкале: доля мощности `bps` (в сотых
/// долях процента от всей мощности алгоритма) при сложности на всю мощность.
fn threshold(p: &Params, bps: u64) -> u64 {
    ((u128::from(bps) << 64) / (10_000 * u128::from(p.block_time_secs))).min(u128::from(u64::MAX)) as u64
}

/// Группа майнеров: пороги находки по алгоритмам [RandomX, KawPoW].
#[derive(Clone, Copy)]
struct Group([u64; 2]);

impl Group {
    fn new(p: &Params, pct: [u64; 2], part_percent: u64) -> Self {
        Self([threshold(p, pct[0] * part_percent), threshold(p, pct[1] * part_percent)])
    }

    /// Нашла ли группа блок на высоте `height` в эту секунду. Второй алгоритм — только
    /// после открытия запасного выхода от метки родителя.
    fn finds(self, p: &Params, rng: &mut Rng, height: u64, parent_time: u64, now: u64) -> bool {
        let a = Algo::assigned(height) as usize;
        if self.0[a] > 0 && rng.next() < self.0[a] {
            return true;
        }
        let other = 1 - a;
        now - parent_time >= p.fallback_after && self.0[other] > 0 && rng.next() < self.0[other]
    }
}

/// Развилка: общий предок, тайная ветка атакующего и публичная ветка честных.
struct Fork {
    base_h: u64,
    base_t: u64,
    private: u64,
    priv_t: u64,
    public: u64,
    pub_t: u64,
    /// Атакующий выложил ветку той же длины, что и честная: сеть разделилась.
    tie: bool,
}

impl Fork {
    const fn new(base_h: u64, base_t: u64) -> Self {
        Self { base_h, base_t, private: 0, priv_t: base_t, public: 0, pub_t: base_t, tie: false }
    }
}

fn simulate(p: &Params, pct: [u64; 2], gamma: u64, strategy: Strategy) -> Outcome {
    let honest_pct = [100 - pct[0], 100 - pct[1]];
    let attacker = Group::new(p, pct, 100);
    let honest_all = Group::new(p, honest_pct, 100);
    let honest_on_attacker = Group::new(p, honest_pct, gamma);
    let honest_on_own = Group::new(p, honest_pct, 100 - gamma);

    let mut rng = Rng(SEED ^ (pct[0] << 32) ^ (pct[1] << 16) ^ gamma);
    let (mut att, mut hon, mut orphaned, mut honest_found) = (0u64, 0u64, 0u64, 0u64);
    let mut f = Fork::new(0, 0);
    let mut now = 0u64;

    while att + hon < BLOCKS {
        now += 1;
        let att_tip = (f.base_h + f.private, if f.private > 0 { f.priv_t } else { f.base_t });
        let pub_tip = (f.base_h + f.public, if f.public > 0 { f.pub_t } else { f.base_t });

        if attacker.finds(p, &mut rng, att_tip.0 + 1, att_tip.1, now) {
            if strategy == Strategy::Honest {
                att += 1;
                f = Fork::new(f.base_h + 1, now);
                continue;
            }
            f.private += 1;
            f.priv_t = now;
            if f.tie {
                // Ничья, и он нашёл следующий: его ветка длиннее.
                att += f.private;
                orphaned += f.public;
                f = Fork::new(f.base_h + f.private, now);
            }
            continue;
        }

        if f.tie {
            if honest_on_attacker.finds(p, &mut rng, att_tip.0 + 1, att_tip.1, now) {
                honest_found += 1;
                att += f.private;
                hon += 1;
                orphaned += f.public;
                f = Fork::new(f.base_h + f.private + 1, now);
            } else if honest_on_own.finds(p, &mut rng, pub_tip.0 + 1, pub_tip.1, now) {
                honest_found += 1;
                hon += f.public + 1;
                f = Fork::new(f.base_h + f.public + 1, now);
            }
            continue;
        }

        if !honest_all.finds(p, &mut rng, pub_tip.0 + 1, pub_tip.1, now) {
            continue;
        }
        honest_found += 1;
        f.public += 1;
        f.pub_t = now;
        match f.private.checked_sub(f.public) {
            // Тайной ветки нет (или она короче): честный блок принят.
            None => {
                hon += f.public;
                f = Fork::new(f.base_h + f.public, now);
            }
            Some(0) => f.tie = true,
            Some(1) => {
                // Был на 2 впереди: выкладывает всё и выбрасывает честный блок.
                att += f.private;
                orphaned += f.public;
                f = Fork::new(f.base_h + f.private, f.priv_t);
            }
            Some(_) => {}
        }
    }
    Outcome { share: att * 1000 / (att + hon), orphaned: orphaned * 1000 / honest_found.max(1) }
}
