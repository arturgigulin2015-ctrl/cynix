//! Голосование майнеров битами поля `version`. SPEC 12.
//!
//! Состояние меняется только на границе окна и вычисляется из цепи:
//! функция получает число голосующих блоков в каждом завершённом окне.
//! При одновременном выполнении порога и таймаута побеждает порог
//! (правило уточнено агентом — docs/JOURNAL.md, запись J-002).

use crate::params::Params;

/// Формат блока в битах 24–31 (SPEC 12.1).
pub const BLOCK_FORMAT: u32 = 1;
/// Число битов голосования (0..=23).
pub const VOTE_BITS: u8 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deployment {
    pub name: &'static str,
    pub bit: u8,
    pub start_height: u64,
    pub timeout_height: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeploymentState {
    Defined,
    Started,
    /// Решение принято в окне `since_window`.
    LockedIn { since_window: u64 },
    Active,
    Failed,
}

/// Голоса окна в пересчёте на полное окно: `yes` из `regular` обычных блоков. Лёгкие блоки (SPEC 3.7,
/// только testnet) почти бесплатны, поэтому не голосуют и в счёт не идут (J-135). Без лёгких
/// блоков `regular = vote_window` и число не меняется.
pub fn window_signals(p: &Params, yes: u64, regular: u64) -> u64 {
    (yes * p.vote_window).checked_div(regular).unwrap_or(0)
}

/// Голосует ли блок с таким `version` за бит.
pub const fn signals(version: u32, bit: u8) -> bool {
    bit < VOTE_BITS && version >> 24 == BLOCK_FORMAT && version & (1 << bit) != 0
}

/// `version` блока, голосующего за перечисленные биты.
pub fn version_with_votes(bits: &[u8]) -> u32 {
    bits.iter()
        .filter(|&&b| b < VOTE_BITS)
        .fold(BLOCK_FORMAT << 24, |v, &b| v | (1 << b))
}

/// Состояние предложения в окне `window` (окно начинается на высоте `window × vote_window`).
/// `signal_count(w)` — сколько блоков окна `w` голосовали за бит; вызывается только для `w < window`.
pub fn state_at_window(
    p: &Params,
    dep: &Deployment,
    window: u64,
    signal_count: impl Fn(u64) -> u64,
) -> DeploymentState {
    use DeploymentState::*;
    let mut state = Defined;
    for w in 0..=window {
        let start = w * p.vote_window;
        state = match state {
            Defined if start >= dep.timeout_height => Failed,
            Defined if start >= dep.start_height => Started,
            Defined => Defined,
            Started if signal_count(w - 1) >= p.vote_threshold => LockedIn { since_window: w },
            Started if start >= dep.timeout_height => Failed,
            Started => Started,
            LockedIn { since_window } if w >= since_window + p.vote_lock_in_windows => Active,
            other => other,
        };
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::MAINNET;
    use DeploymentState::*;

    const W: u64 = 5040;

    fn dep() -> Deployment {
        // Голосование с окна 2, таймаут через год.
        Deployment { name: "test", bit: 3, start_height: 2 * W, timeout_height: 2 * W + 262_800 }
    }

    #[test]
    fn version_bits_roundtrip() {
        let v = version_with_votes(&[0, 3, 23, 30]);
        assert!(signals(v, 0) && signals(v, 3) && signals(v, 23));
        assert!(!signals(v, 1));
        assert!(!signals(v, 30), "бит вне 0..=23 не голос");
        assert!(!signals(0x0000_0008, 3), "без формата блока голос не считается");
    }

    #[test]
    fn light_blocks_do_not_vote() {
        assert_eq!(window_signals(&MAINNET, 4536, W), 4536, "без лёгких блоков — как есть");
        assert_eq!(window_signals(&MAINNET, 4535, W), 4535);
        assert_eq!(window_signals(&MAINNET, 90, 100), MAINNET.vote_threshold);
        assert_eq!(window_signals(&MAINNET, 89, 100), 4485);
        assert_eq!(window_signals(&MAINNET, 0, 0), 0);
    }

    /// Списки предложений сетей: биты и сроки верны, занятый бит не раздан дважды.
    #[test]
    fn deployments_are_sane() {
        use crate::params::{REGTEST, TESTNET};
        for p in [&MAINNET, &TESTNET, &REGTEST] {
            for (i, d) in p.deployments.iter().enumerate() {
                assert!(d.bit < VOTE_BITS && d.start_height < d.timeout_height, "{}", d.name);
                assert!(!d.name.is_empty() && d.name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'), "{}", d.name);
                for o in &p.deployments[..i] {
                    assert_ne!(o.name, d.name);
                    // Принятое в последнем окне ещё ждёт включения: до него бит занят.
                    let free = |x: &Deployment| x.timeout_height + (p.vote_lock_in_windows + 1) * p.vote_window;
                    assert!(o.bit != d.bit || free(o) <= d.start_height || free(d) <= o.start_height, "{} и {}", o.name, d.name);
                }
            }
        }
    }

    #[test]
    fn full_activation_path() {
        let yes = |w: u64| if w == 2 { MAINNET.vote_threshold } else { 0 };
        assert_eq!(state_at_window(&MAINNET, &dep(), 1, yes), Defined);
        assert_eq!(state_at_window(&MAINNET, &dep(), 2, yes), Started);
        assert_eq!(state_at_window(&MAINNET, &dep(), 3, yes), LockedIn { since_window: 3 });
        assert_eq!(state_at_window(&MAINNET, &dep(), 6, yes), LockedIn { since_window: 3 });
        // SPEC 12.3: 1 окно голосования + 4 окна ожидания.
        assert_eq!(state_at_window(&MAINNET, &dep(), 7, yes), Active);
        assert_eq!(state_at_window(&MAINNET, &dep(), 100, yes), Active, "ACTIVE окончательно");
    }

    #[test]
    fn threshold_is_inclusive() {
        let just = |_| MAINNET.vote_threshold;
        let below = |_| MAINNET.vote_threshold - 1;
        assert_eq!(state_at_window(&MAINNET, &dep(), 3, just), LockedIn { since_window: 3 });
        assert_eq!(state_at_window(&MAINNET, &dep(), 3, below), Started);
    }

    #[test]
    fn fails_after_timeout() {
        let last = dep().timeout_height.div_ceil(W);
        assert_eq!(state_at_window(&MAINNET, &dep(), last - 1, |_| 0), Started);
        assert_eq!(state_at_window(&MAINNET, &dep(), last, |_| 0), Failed);
        let votes_after_fail = |w: u64| if w >= last { W } else { 0 };
        assert_eq!(state_at_window(&MAINNET, &dep(), last + 50, votes_after_fail), Failed, "FAILED окончательно");
    }

    #[test]
    fn threshold_beats_timeout_in_same_window() {
        let last = dep().timeout_height.div_ceil(W);
        let late_yes = |w: u64| if w == last - 1 { W } else { 0 };
        assert_eq!(state_at_window(&MAINNET, &dep(), last, late_yes), LockedIn { since_window: last });
    }

    #[test]
    fn start_height_not_on_window_boundary() {
        let d = Deployment { start_height: 2 * W + 1, ..dep() };
        assert_eq!(state_at_window(&MAINNET, &d, 2, |_| 0), Defined);
        assert_eq!(state_at_window(&MAINNET, &d, 3, |_| 0), Started);
    }
}
