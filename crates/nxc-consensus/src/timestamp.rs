//! Правила временных меток. SPEC 3.4.
//!
//! - Метка блока строго больше метки родителя (J-010).
//! - Метка блока строго больше медианы последних `mtp_window` меток (MTP).
//! - Метка не дальше `future_time_limit` секунд впереди часов узла (FTL).
//!
//! «Больше родителя» и MTP — правила консенсуса: такой блок невалиден навсегда.
//! При монотонных метках MTP следует из правила родителя; проверка оставлена как
//! вторая линия защиты и потому, что её ждут от любой реализации по SPEC.
//! FTL зависит от часов конкретного узла: блок «из будущего» не отвергается навсегда,
//! узел откладывает его, пока его часы не догонят метку (J-009).

use crate::params::Params;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimestampError {
    /// Метка не больше метки родителя. Блок невалиден.
    NotAfterParent { timestamp: u64, parent: u64 },
    /// Метка не больше медианы прошлых меток. Блок невалиден.
    NotAfterMedian { timestamp: u64, median: u64 },
    /// Метка слишком далеко в будущем по часам узла. Блок отложить, не банить.
    TooFarInFuture { timestamp: u64, limit: u64 },
}

/// Медиана последних `mtp_window` меток (от старых к новым).
/// Пустая история (genesis) → 0. При чётном числе меток берётся верхняя из двух средних.
pub fn median_time_past(p: &Params, recent: &[u64]) -> u64 {
    let window = usize::try_from(p.mtp_window).unwrap_or(usize::MAX);
    let tail = &recent[recent.len().saturating_sub(window)..];
    if tail.is_empty() {
        return 0;
    }
    let mut sorted = tail.to_vec();
    sorted.sort_unstable();
    sorted[sorted.len() / 2]
}

/// Проверка метки нового блока.
/// `parent` — метка родителя, `median` — `median_time_past` по предкам блока,
/// `node_clock` — часы проверяющего узла (UTC, секунды).
pub fn check_timestamp(
    p: &Params,
    timestamp: u64,
    parent: u64,
    median: u64,
    node_clock: u64,
) -> Result<(), TimestampError> {
    if timestamp <= parent {
        return Err(TimestampError::NotAfterParent { timestamp, parent });
    }
    if timestamp <= median {
        return Err(TimestampError::NotAfterMedian { timestamp, median });
    }
    let limit = node_clock.saturating_add(p.future_time_limit);
    if timestamp > limit {
        return Err(TimestampError::TooFarInFuture { timestamp, limit });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::MAINNET;

    #[test]
    fn median_of_empty_and_short_history() {
        assert_eq!(median_time_past(&MAINNET, &[]), 0);
        assert_eq!(median_time_past(&MAINNET, &[500]), 500);
        assert_eq!(median_time_past(&MAINNET, &[100, 300]), 300, "чётное число — верхняя средняя");
        assert_eq!(median_time_past(&MAINNET, &[300, 100, 200]), 200, "порядок не важен");
    }

    #[test]
    fn median_uses_only_last_window() {
        let mut ts: Vec<u64> = vec![1_000_000; 50];
        ts.extend((1..=11).map(|i| i * 10));
        assert_eq!(median_time_past(&MAINNET, &ts), 60);
    }

    #[test]
    fn one_liar_cannot_move_median() {
        // 10 честных меток по 120 с и одна «через сутки».
        let mut ts: Vec<u64> = (1..=10).map(|i| i * 120).collect();
        ts.push(86_400);
        assert_eq!(median_time_past(&MAINNET, &ts), 720);
    }

    /// Регрессия J-010: метка между MTP и родителем раньше проходила, теперь — нет.
    #[test]
    fn must_be_strictly_after_parent() {
        assert_eq!(
            check_timestamp(&MAINNET, 1000, 1000, 500, 1000),
            Err(TimestampError::NotAfterParent { timestamp: 1000, parent: 1000 })
        );
        assert_eq!(
            check_timestamp(&MAINNET, 700, 1000, 500, 1000),
            Err(TimestampError::NotAfterParent { timestamp: 700, parent: 1000 })
        );
        assert_eq!(check_timestamp(&MAINNET, 1001, 1000, 500, 1000), Ok(()));
    }

    #[test]
    fn must_be_strictly_after_median() {
        // Родитель ниже медианы бывает только в чужой (невалидной) цепи — проверка всё равно ловит.
        assert_eq!(
            check_timestamp(&MAINNET, 1000, 0, 1000, 1000),
            Err(TimestampError::NotAfterMedian { timestamp: 1000, median: 1000 })
        );
    }

    #[test]
    fn future_limit_is_120_and_inclusive() {
        assert_eq!(MAINNET.future_time_limit, 120);
        let clock = 10_000;
        assert_eq!(check_timestamp(&MAINNET, clock + 120, 0, 0, clock), Ok(()));
        assert_eq!(
            check_timestamp(&MAINNET, clock + 121, 0, 0, clock),
            Err(TimestampError::TooFarInFuture { timestamp: clock + 121, limit: clock + 120 })
        );
    }

    #[test]
    fn past_timestamp_is_fine_if_after_parent() {
        // Метка позади часов узла допустима, если она после родителя.
        assert_eq!(check_timestamp(&MAINNET, 501, 500, 400, 1_000_000), Ok(()));
    }
}
