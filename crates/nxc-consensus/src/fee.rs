//! Комиссия перевода и её распределение, плавно зависящие от заполненности лимита. SPEC 2.4, 4.1 (J-018).
//!
//! Заполненность — сколько монет в обращении от лимита 50 млн. До мягкого порога
//! (`fee_soft_knee_bps`, 40 млн) всё постоянно. Дальше значения меняются по каждому атому
//! (J-076): от 40 до 45 млн — мягко, проходится `fee_soft_share_percent` (25%) пути;
//! от 45 млн (`fee_knee_bps`) до лимита — остальные 75%:
//! ```text
//! w      = 0 до 40 млн; 25% · (c − 40)/5 до 45 млн; 25% + 75% · (c − 45)/5 до 50 млн; 100% дальше
//! value  = low · (1 − w) + high · w
//! ```
//! - комиссия: `max(сумма · rate / 10 000, MIN_FEE)`, rate 0.25% → 1%;
//! - доля фонда: 80% → 50%; майнеру всегда 10%; остальное сжигается: 10% → 40%.
//!
//! Чем ближе к лимиту, тем больше сжигается и тем меньше монет в обращении. Сжигание
//! освобождает место для награды (SPEC 3.5), поэтому число монет колеблется у той точки,
//! где сжигание равно выпуску: много переводов — монет меньше, мало — больше.

use crate::params::Params;

/// Плавное значение между `low` (до порога) и `high` (на лимите), умноженное на `amount`,
/// делённое на `denom`. Всё в `u128`, деление вниз.
fn ramp(p: &Params, circulating: u64, low: u64, high: u64, amount: u64, denom: u64) -> u64 {
    const W: u128 = 1_000_000_000; // вес в миллиардных
    let cap = u128::from(p.supply_cap);
    let soft = cap * u128::from(p.fee_soft_knee_bps) / 10_000;
    let knee = (cap * u128::from(p.fee_knee_bps) / 10_000).max(soft);
    let c = u128::from(circulating).min(cap);
    let soft_w = W * u128::from(p.fee_soft_share_percent) / 100;
    let w = if c <= soft {
        0
    } else if c <= knee {
        soft_w * (c - soft) / (knee - soft).max(1)
    } else {
        soft_w + (W - soft_w) * (c - knee) / (cap - knee).max(1)
    };
    let mixed = u128::from(low) * (W - w) + u128::from(high) * w;
    let value = u128::from(amount) * mixed / (W * u128::from(denom));
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// Минимальная комиссия транзакции размером `size_bytes`: `MIN_FEE` за каждые
/// начатые `fee_size_bytes` байт (J-029). Блок ограничен байтами — платить за байты.
pub fn min_fee_for_size(p: &Params, size_bytes: u64) -> u64 {
    p.min_fee.saturating_mul(size_bytes.div_ceil(p.fee_size_bytes.max(1)).max(1))
}

/// Обязательная комиссия перевода суммы `amount` размером `size_bytes` при `circulating`
/// монет в обращении: процент от суммы, но не меньше минимальной за размер.
/// Платить больше разрешено.
pub fn required_fee(p: &Params, amount: u64, size_bytes: u64, circulating: u64) -> u64 {
    ramp(p, circulating, p.fee_rate_low_bps, p.fee_rate_high_bps, amount, 10_000).max(min_fee_for_size(p, size_bytes))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeSplit {
    pub miner: u64,
    pub fund: u64,
    /// Сжигается: `circulating_supply` уменьшается.
    pub burned: u64,
}

/// Распределение суммы комиссий блока. Майнеру и фонду — вниз, остаток сжигается.
pub fn split_fees(p: &Params, fees: u64, circulating: u64) -> FeeSplit {
    let miner = (u128::from(fees) * u128::from(p.fee_miner_percent) / 100) as u64;
    let mut fund = ramp(p, circulating, p.fee_fund_low_percent, p.fee_fund_high_percent, fees, 100);
    // За лимитом (хвостовая награда) доля фонда падает до 0 на ширине полосы — сгорает больше (J-073).
    if circulating > p.supply_cap {
        let band = (u128::from(p.supply_cap) * u128::from(p.overflow_band_bps) / 10_000).max(1);
        let over = u128::from(circulating - p.supply_cap).min(band);
        fund = (u128::from(fund) * (band - over) / band) as u64;
    }
    FeeSplit { miner, fund, burned: fees - miner - fund }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::amount::COIN;
    use crate::params::MAINNET;

    const KNEE: u64 = 45_000_000 * COIN;
    const SOFT: u64 = 40_000_000 * COIN;
    const CAP: u64 = 50_000_000 * COIN;

    /// За лимитом доля фонда падает до 0 на полосе 0.2% лимита, сжигание растёт (J-073).
    #[test]
    fn above_cap_fund_share_falls_and_burn_grows() {
        let p = &MAINNET;
        let fees = 100 * COIN;
        let at_cap = split_fees(p, fees, CAP);
        assert_eq!((at_cap.miner, at_cap.fund, at_cap.burned), (10 * COIN, 50 * COIN, 40 * COIN));
        let half = split_fees(p, fees, CAP + 50_000 * COIN);
        assert_eq!((half.fund, half.burned), (25 * COIN, 65 * COIN));
        let full = split_fees(p, fees, CAP + 100_000 * COIN);
        assert_eq!((full.miner, full.fund, full.burned), (10 * COIN, 0, 90 * COIN));
        assert_eq!(split_fees(p, fees, CAP + 1_000_000 * COIN).burned, 90 * COIN, "дальше — не больше");
    }

    #[test]
    fn fee_is_flat_below_knee_and_rises_to_cap() {
        let p = &MAINNET;
        // 0.25% от 1000 NXC = 2.5 NXC.
        assert_eq!(required_fee(p, 1_000 * COIN, 159, 0), 25 * COIN / 10);
        assert_eq!(required_fee(p, 1_000 * COIN, 159, SOFT), 25 * COIN / 10);
        // 45 млн — пройдена четверть пути: 0.25% + 0.75%·¼ = 0.4375%.
        assert_eq!(required_fee(p, 1_000 * COIN, 159, KNEE), 4_375 * COIN / 1_000);
        // 47.5 млн — четверть + половина остатка: 0.25% + 0.75%·(¼ + ¾·½) = 0.71875%.
        assert_eq!(required_fee(p, 1_000 * COIN, 159, KNEE + 2_500_000 * COIN), 71_875 * COIN / 10_000);
        assert_eq!(required_fee(p, 1_000 * COIN, 159, CAP), 10 * COIN);
        // Выше лимита (не бывает, но функция не доверяет входу) — как на лимите.
        assert_eq!(required_fee(p, 1_000 * COIN, 159, u64::MAX), 10 * COIN);
    }

    #[test]
    fn small_transfers_pay_min_fee() {
        assert_eq!(required_fee(&MAINNET, 0, 159, 0), MAINNET.min_fee);
        assert_eq!(required_fee(&MAINNET, COIN / 100, 159, 0), MAINNET.min_fee);
    }

    #[test]
    fn fee_grows_monotonically_with_supply() {
        let mut prev = 0;
        for step in 0..=100 {
            let circ = SOFT + step * 100_000 * COIN;
            let fee = required_fee(&MAINNET, 1_000_000 * COIN, 159, circ);
            assert!(fee >= prev);
            prev = fee;
        }
    }

    #[test]
    fn split_shifts_from_fund_to_burn() {
        let p = &MAINNET;
        assert_eq!(split_fees(p, 100 * COIN, 0), FeeSplit { miner: 10 * COIN, fund: 80 * COIN, burned: 10 * COIN });
        assert_eq!(split_fees(p, 100 * COIN, CAP), FeeSplit { miner: 10 * COIN, fund: 50 * COIN, burned: 40 * COIN });
        // 45 млн: четверть пути — фонд 80 − 30·¼ = 72.5%, сжигание 17.5%.
        let mid = split_fees(p, 100 * COIN, KNEE);
        assert_eq!(mid.fund, 725 * COIN / 10);
        assert_eq!(mid.burned, 175 * COIN / 10);
    }

    #[test]
    fn split_always_sums_to_input() {
        for fees in (0..500).chain([COIN - 1, 7 * COIN + 3, u64::MAX / 2]) {
            for circ in [0, SOFT, SOFT + 7, KNEE, KNEE + 1, KNEE + 333_333_333, CAP] {
                let s = split_fees(&MAINNET, fees, circ);
                assert_eq!(s.miner + s.fund + s.burned, fees);
            }
        }
    }

    #[test]
    fn min_fee_grows_with_size() {
        let p = &MAINNET;
        assert_eq!(min_fee_for_size(p, 159), p.min_fee, "обычный перевод — одна единица");
        assert_eq!(min_fee_for_size(p, 160), p.min_fee);
        assert_eq!(min_fee_for_size(p, 161), 2 * p.min_fee);
        assert_eq!(min_fee_for_size(p, 159 + 256), 3 * p.min_fee, "memo 256 — втрое");
        assert_eq!(min_fee_for_size(p, 0), p.min_fee, "не меньше одной единицы");
        // Крупный перевод платит процент, размер не важен.
        assert_eq!(required_fee(p, 1_000 * COIN, 415, 0), 25 * COIN / 10);
    }
}
