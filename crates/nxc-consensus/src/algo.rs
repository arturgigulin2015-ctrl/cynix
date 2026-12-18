//! Выбор алгоритма блока и «запасной выход». SPEC 2.1, 3.2 (J-011).
//!
//! - Назначенный алгоритм задаётся высотой: чётная — RandomX, нечётная — KawPoW (J-016).
//!   Не хешем: иначе атакующий с одним алгоритмом выбрасывает свои блоки, после которых
//!   назначен чужой алгоритм («перебор»), и обходится без него (J-015).
//! - Если с метки родителя прошло не меньше `fallback_after` секунд, блок можно найти
//!   любым алгоритмом («запасной блок»). Иначе майнеры одного алгоритма, уйдя или
//!   перестав майнить, останавливают всю сеть: следующий блок их алгоритма никто не найдёт.
//! - Запасной блок проверяется сложностью своего алгоритма. В LWMA своего алгоритма
//!   он попадает со временем `elapsed − fallback_after`: его майнеры работали только
//!   после открытия выхода, и полное время ложно уронило бы их сложность.

use crate::params::Params;

/// Алгоритм PoW (SPEC 3.2). Индекс — позиция в `Params::initial_difficulty`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algo {
    RandomX = 0,
    KawPow = 1,
}

impl Algo {
    /// Назначенный алгоритм блока высоты `height`: чётная — RandomX, нечётная — KawPoW.
    pub const fn assigned(height: u64) -> Self {
        if height.is_multiple_of(2) { Self::RandomX } else { Self::KawPow }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlgoError {
    /// Блок не назначенного алгоритма до открытия запасного выхода. Блок невалиден.
    FallbackNotOpen { assigned: Algo, got: Algo, elapsed: u64, opens_at: u64 },
}

/// Проверка алгоритма блока. `elapsed` — метка блока минус метка родителя (≥ 1 по SPEC 3.4).
pub fn check_algo(p: &Params, assigned: Algo, block_algo: Algo, elapsed: u64) -> Result<(), AlgoError> {
    if block_algo == assigned || elapsed >= p.fallback_after {
        Ok(())
    } else {
        Err(AlgoError::FallbackNotOpen { assigned, got: block_algo, elapsed, opens_at: p.fallback_after })
    }
}

/// Время решения блока для LWMA его алгоритма (SPEC 3.3, J-017).
///
/// `elapsed` — метка блока минус метка родителя; `since_grandparent` — минус метка блока
/// на 2 назад (`None` у блока высоты 1). Обычный блок:
/// ```text
/// st = (w · elapsed + (100 − w) · since_grandparent / 2) / 100,   w = lwma_parent_weight_percent
/// ```
/// Метку родителя ставит майнер другого алгоритма. Ложная метка «в прошлое» уменьшает
/// `elapsed` его блока и на столько же увеличивает `elapsed` следующего — время переносится
/// из алгоритма в алгоритм. Половина времени от блока на 2 назад не зависит от метки
/// родителя, поэтому переносится только доля `w`. При `w > 0` LWMA по-прежнему видит,
/// какой алгоритм быстрее.
/// Запасной блок: `elapsed − fallback_after` (минимум 1 с), без смешивания.
pub fn lwma_solvetime(p: &Params, assigned: Algo, block_algo: Algo, elapsed: u64, since_grandparent: Option<u64>) -> i64 {
    let worked = if block_algo != assigned {
        elapsed.saturating_sub(p.fallback_after).max(1)
    } else if let Some(gp) = since_grandparent {
        let w = u128::from(p.lwma_parent_weight_percent.min(100));
        let mixed = (w * 2 * u128::from(elapsed) + (100 - w) * u128::from(gp)) / 200;
        u64::try_from(mixed).unwrap_or(u64::MAX).max(1)
    } else {
        elapsed
    };
    i64::try_from(worked).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::MAINNET;

    #[test]
    fn assigned_alternates_by_height() {
        assert_eq!(Algo::assigned(0), Algo::RandomX);
        assert_eq!(Algo::assigned(1), Algo::KawPow);
        assert_eq!(Algo::assigned(2), Algo::RandomX);
        assert_eq!(Algo::assigned(u64::MAX), Algo::KawPow);
        assert_eq!(Algo::assigned(u64::MAX - 1), Algo::RandomX);
    }

    #[test]
    fn assigned_algo_always_allowed() {
        assert_eq!(check_algo(&MAINNET, Algo::RandomX, Algo::RandomX, 1), Ok(()));
        assert_eq!(check_algo(&MAINNET, Algo::KawPow, Algo::KawPow, 1), Ok(()));
    }

    #[test]
    fn other_algo_only_after_fallback() {
        let f = MAINNET.fallback_after;
        assert_eq!(
            check_algo(&MAINNET, Algo::RandomX, Algo::KawPow, f - 1),
            Err(AlgoError::FallbackNotOpen { assigned: Algo::RandomX, got: Algo::KawPow, elapsed: f - 1, opens_at: f })
        );
        assert_eq!(check_algo(&MAINNET, Algo::RandomX, Algo::KawPow, f), Ok(()));
    }

    #[test]
    fn fallback_block_counts_only_worked_time() {
        let f = MAINNET.fallback_after;
        assert_eq!(lwma_solvetime(&MAINNET, Algo::RandomX, Algo::RandomX, f + 100, None), (f + 100) as i64);
        assert_eq!(lwma_solvetime(&MAINNET, Algo::RandomX, Algo::KawPow, f + 100, Some(5_000)), 100);
        assert_eq!(lwma_solvetime(&MAINNET, Algo::RandomX, Algo::KawPow, f, None), 1, "минимум 1 с");
    }

    #[test]
    fn solvetime_mixes_parent_and_grandparent() {
        let p = |w| Params { lwma_parent_weight_percent: w, ..MAINNET };
        let rx = Algo::RandomX;
        // Родитель 100 с назад, блок на 2 назад — 300 с назад (половина — 150).
        assert_eq!(lwma_solvetime(&p(100), rx, rx, 100, Some(300)), 100);
        assert_eq!(lwma_solvetime(&p(0), rx, rx, 100, Some(300)), 150);
        assert_eq!(lwma_solvetime(&p(50), rx, rx, 100, Some(300)), 125);
        // Первый блок после genesis — только от родителя.
        assert_eq!(lwma_solvetime(&p(50), rx, rx, 100, None), 100);
        // Минимум 1 с.
        assert_eq!(lwma_solvetime(&p(50), rx, rx, 1, Some(1)), 1);
    }

    #[test]
    fn lie_moves_only_parent_weight_share() {
        // Честно: блоки по 120 с. RandomX занижает метку на 100 с: его время 20, следующее 220.
        let p = Params { lwma_parent_weight_percent: 50, ..MAINNET };
        let (rx, kp) = (Algo::RandomX, Algo::KawPow);
        let liar = lwma_solvetime(&p, rx, rx, 20, Some(140));
        let next = lwma_solvetime(&p, kp, kp, 220, Some(240));
        // Без смешивания было бы 20 и 220: KawPoW +100 с. Теперь KawPoW +50 с,
        // RandomX −75 с сейчас и +25 с на своём следующем блоке.
        assert_eq!(liar, 45);
        assert_eq!(next, 170);
    }
}
