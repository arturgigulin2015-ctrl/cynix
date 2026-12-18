//! Сложность LWMA, отдельно для каждого алгоритма. SPEC 3.3.
//!
//! Сложность здесь — ожидаемое число хешей на блок (`u128`), а не 256-битный target:
//! `target = (2^256 − 1) / difficulty` считается только при проверке PoW (крейт `nxc-chain`).
//!
//! Выборка для алгоритма A — последние `lwma_window` блоков алгоритма A, от старых к новым.
//! Время решения блока = его метка времени минус метка его РОДИТЕЛЯ (любого алгоритма):
//! алгоритм следующего блока задан хешем предыдущего, поэтому всё это время блок
//! искали только майнеры A (SPEC 3.3, docs/JOURNAL.md J-005).
//!
//! ```text
//! st_i   = clamp(solvetime_i, −k·T, k·T)
//! L      = Σ i · st_i,  i = 1..n           (новые блоки весят больше)
//! L      = max(L, n(n+1)/2 · T / 10)        (не больше ×10 за шаг, защита от L ≤ 0)
//! next_D = Σ D_i · T · (n+1) · 99 / (2 · L · 100)
//! next_D = clamp(next_D, min_difficulty, max_difficulty)
//! ```
//! Множитель 99/100 (`lwma_adjust_percent`) — как в эталонной LWMA: без него
//! среднее время блока на ~1.3% выше цели (найдено симулятором, J-007).

use crate::algo::Algo;
use crate::params::Params;

/// Один блок алгоритма в окне LWMA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LwmaSample {
    /// Метка блока минус метка родителя, секунды. В валидной цепи ≥ 1 (SPEC 3.4),
    /// но тип знаковый, а LWMA сама ограничивает значение — функция не доверяет входу.
    pub solvetime: i64,
    /// Сложность, с которой блок был найден.
    pub difficulty: u128,
}

/// Сложность следующего блока алгоритма `algo`.
/// `samples` — последние блоки этого алгоритма от старых к новым; берутся не больше `lwma_window` последних.
pub fn next_difficulty(p: &Params, algo: Algo, samples: &[LwmaSample]) -> u128 {
    let window = usize::try_from(window_for(p, samples)).unwrap_or(usize::MAX);
    let samples = &samples[samples.len().saturating_sub(window)..];
    if samples.is_empty() {
        return p.initial_difficulty[algo as usize];
    }

    let t = i128::from(p.block_time_secs);
    let clamp = t * i128::from(p.solvetime_clamp);
    let n = samples.len() as i128;

    let mut weighted: i128 = 0;
    let mut sum_d: u128 = 0;
    for (i, s) in samples.iter().enumerate() {
        let st = i128::from(s.solvetime).clamp(-clamp, clamp);
        weighted += (i as i128 + 1) * st;
        sum_d += s.difficulty.min(p.max_difficulty);
    }

    let k = n * (n + 1) / 2 * t;
    let weighted = weighted.max(k / 10) as u128;
    // sum_d ≤ 60 · 2^96, · T · (n+1) · 99 ≤ 2^122 — в u128 помещается.
    let next = sum_d * (t as u128) * ((n + 1) as u128) * p.lwma_adjust_percent / (2 * weighted * 100);
    next.clamp(p.min_difficulty, p.max_difficulty)
}

/// Окно для следующего блока (J-020…J-022) по среднему времени решения последних
/// `lwma_trigger_blocks` блоков алгоритма (T = 120 с):
/// - ≥ 200% T — майнеры резко ушли, окно 15; ≥ 150% — 30 (сложность падает быстро);
/// - ≤ 50% T — мощность резко выросла, окно 45; ≤ 67% — без смены (растёт осторожно);
/// - иначе обычное `lwma_window` (60).
///
/// Несимметрично нарочно: медленная сеть опаснее быстрой, а ложь метками «в прошлое»
/// выглядит как быстрые блоки — короткое окно на быстрой стороне ей бы помогало.
///
/// Считается только по данным цепи, поэтому у всех узлов одинаково.
pub fn window_for(p: &Params, samples: &[LwmaSample]) -> u64 {
    let k = usize::try_from(p.lwma_trigger_blocks).unwrap_or(usize::MAX);
    if k == 0 || samples.len() < k {
        return p.lwma_window;
    }
    let t = i128::from(p.block_time_secs);
    let clamp = t * i128::from(p.solvetime_clamp);
    let sum: i128 = samples[samples.len() - k..].iter().map(|s| i128::from(s.solvetime).clamp(-clamp, clamp)).sum();
    // Сравнение среднего с процентом от T без деления: sum · 100 против k · T · percent.
    let target = k as i128 * t;
    let at_least = |pct: u64| sum * 100 >= target * i128::from(pct);
    let at_most = |pct: u64| sum * 100 <= target * i128::from(pct);
    if at_least(p.lwma_slow_strong_percent) {
        p.lwma_slow_strong_window
    } else if at_least(p.lwma_slow_mid_percent) {
        p.lwma_slow_mid_window
    } else if at_most(p.lwma_fast_strong_percent) {
        p.lwma_fast_strong_window
    } else if at_most(p.lwma_fast_mid_percent) {
        p.lwma_fast_mid_window
    } else {
        p.lwma_window
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::MAINNET;

    const T: i64 = 120;
    const D: u128 = 1_000_000;
    /// D с поправкой 99/100: результат при «идеальных» временах.
    const D_ADJ: u128 = D * 99 / 100;

    fn window(solvetime: i64, d: u128, n: usize) -> Vec<LwmaSample> {
        vec![LwmaSample { solvetime, difficulty: d }; n]
    }

    #[test]
    fn empty_window_uses_initial() {
        assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &[]), MAINNET.initial_difficulty[0]);
        assert_eq!(next_difficulty(&MAINNET, Algo::KawPow, &[]), MAINNET.initial_difficulty[1]);
    }

    #[test]
    fn on_target_keeps_difficulty() {
        for n in [1, 2, 10, 60] {
            assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &window(T, D, n)), D_ADJ, "n={n}");
        }
    }

    #[test]
    fn fast_blocks_raise_slow_blocks_lower() {
        assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &window(T / 2, D, 60)), 2 * D_ADJ);
        assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &window(T * 2, D, 60)), D_ADJ / 2);
    }

    #[test]
    fn only_last_window_counts() {
        let mut s = window(T * 5, D, 100);
        s.extend(window(T, D, 60));
        assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &s), D_ADJ);
    }

    #[test]
    fn recent_blocks_weigh_more() {
        // Одинаковый набор времён, разный порядок: быстрые блоки в конце сильнее поднимают сложность.
        let mut fast_last = window(T * 2, D, 30);
        fast_last.extend(window(T / 2, D, 30));
        let mut fast_first = window(T / 2, D, 30);
        fast_first.extend(window(T * 2, D, 30));
        let a = next_difficulty(&MAINNET, Algo::RandomX, &fast_last);
        let b = next_difficulty(&MAINNET, Algo::RandomX, &fast_first);
        assert!(a > D && b < D, "a={a} b={b}");
    }

    #[test]
    fn solvetime_is_clamped() {
        // Один блок с меткой «через сутки» действует как 6T, а не как 720T.
        let mut s = window(T, D, 59);
        s.push(LwmaSample { solvetime: 86_400, difficulty: D });
        let mut s6 = window(T, D, 59);
        s6.push(LwmaSample { solvetime: 6 * T, difficulty: D });
        assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &s), next_difficulty(&MAINNET, Algo::RandomX, &s6));
    }

    #[test]
    fn negative_or_zero_times_cap_growth_at_10x() {
        assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &window(-6 * T, D, 60)), 10 * D_ADJ);
        assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &window(0, D, 60)), 10 * D_ADJ);
    }

    #[test]
    fn respects_min_and_max() {
        assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &window(6 * T, 1, 60)), MAINNET.min_difficulty);
        let huge = window(1, MAINNET.max_difficulty, 60);
        assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &huge), MAINNET.max_difficulty);
        let over = window(T, u128::MAX, 60);
        // Сложности выше максимума обрезаются до него, дальше обычная формула с поправкой 99/100.
        assert_eq!(next_difficulty(&MAINNET, Algo::RandomX, &over), MAINNET.max_difficulty * 99 / 100, "без переполнения");
    }

    #[test]
    fn window_depends_on_direction_and_strength() {
        let p = &MAINNET;
        // Мало блоков — обычное окно.
        assert_eq!(window_for(p, &window(5 * T, D, 9)), 60);
        // Ровно 120 с — обычное.
        assert_eq!(window_for(p, &window(T, D, 60)), 60);
        // Медленно: 150% → 30, 200% → 15, чуть ниже порогов — предыдущий уровень.
        assert_eq!(window_for(p, &window(T * 3 / 2 - 1, D, 60)), 60);
        assert_eq!(window_for(p, &window(T * 3 / 2, D, 60)), 30);
        assert_eq!(window_for(p, &window(2 * T - 1, D, 60)), 30);
        assert_eq!(window_for(p, &window(2 * T, D, 60)), 15);
        // Быстро: 67% → без смены, 50% → 45.
        assert_eq!(window_for(p, &window(T * 67 / 100, D, 60)), 60);
        assert_eq!(window_for(p, &window(T / 2 + 1, D, 60)), 60);
        assert_eq!(window_for(p, &window(T / 2, D, 60)), 45);
        // Решают только последние 10 блоков.
        let mut s = window(T, D, 50);
        s.extend(window(3 * T, D, 10));
        assert_eq!(window_for(p, &s), 15);
        s.extend(window(T, D, 10));
        assert_eq!(window_for(p, &s), 60);
    }

    #[test]
    fn windows_equal_to_normal_mean_off() {
        let p = Params {
            lwma_slow_mid_window: 60,
            lwma_slow_strong_window: 60,
            lwma_fast_strong_window: 60,
            ..MAINNET
        };
        assert_eq!(window_for(&p, &window(5 * T, D, 60)), 60);
        assert_eq!(window_for(&p, &window(1, D, 60)), 60);
    }
}
