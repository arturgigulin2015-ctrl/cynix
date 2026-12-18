//! Награда за блок. SPEC 3.5.
//!
//! ```text
//! remaining = CAP − circulating_supply
//! curve     = BASE × remaining / CAP        (u128, деление вниз)
//! curve     = (curve / STEP) × STEP         (округление вниз до 0.01)
//! epoch_reward = max(curve, TAIL)                       — на первом блоке эпохи
//! reward       = max(min(epoch_reward, CAP − circulating), TAIL) — на КАЖДОМ блоке
//!                (хвост выплачивается всегда, даже за лимитом; за лимитом растёт сжигание — J-073)
//! ```
//! Награда эпохи считается по `circulating_supply` на первом блоке эпохи
//! из `reward_epoch` блоков. Ограничение остатком до лимита применяется
//! к каждому блоку: иначе блоки 2..10 эпохи перескакивают лимит
//! (найдено симулятором — docs/JOURNAL.md, J-003).

use crate::params::Params;

/// Награда эпохи по количеству монет в обращении на первом блоке эпохи.
pub fn epoch_reward(p: &Params, circulating_at_epoch_start: u64) -> u64 {
    let remaining = p.supply_cap.saturating_sub(circulating_at_epoch_start);
    let curve = (u128::from(p.base_reward) * u128::from(remaining) / u128::from(p.supply_cap)) as u64;
    let curve = curve / p.reward_step * p.reward_step;
    curve.max(p.tail_reward)
}

/// Награда конкретного блока: награда эпохи, но не больше остатка до лимита сейчас —
/// и не меньше хвостовой: майнер у лимита получает хвост всегда, даже если монеты выйдут за
/// лимит (тогда сжигание комиссий растёт, `fee::split_fees`, J-073).
/// Жёсткий потолок — лимит плюс полоса 0.2% (50.1 млн): выше хвост не платится (J-074).
pub fn block_reward(p: &Params, epoch_reward: u64, circulating_now: u64) -> u64 {
    let tail = p.tail_reward.min(ceiling(p).saturating_sub(circulating_now));
    epoch_reward.min(p.supply_cap.saturating_sub(circulating_now)).max(tail)
}

/// Потолок: лимит плюс полоса (50.1 млн).
pub fn ceiling(p: &Params) -> u64 {
    p.supply_cap.saturating_add((u128::from(p.supply_cap) * u128::from(p.overflow_band_bps) / 10_000) as u64)
}

/// Доплата майнеру из фонда, когда до потолка не хватает места даже на хвостовую награду
/// (J-075): вместе с тем, что ещё можно выпустить, майнер получает `ceiling_fund_reward`,
/// но фонд платит не больше, чем в нём есть. Число монет от доплаты не меняется — это перевод.
pub fn ceiling_fund_payment(p: &Params, circulating: u64, fund_balance: u64) -> u64 {
    let room = ceiling(p).saturating_sub(circulating);
    if room >= p.tail_reward {
        return 0;
    }
    p.ceiling_fund_reward.saturating_sub(room).min(fund_balance)
}

/// Первый блок эпохи награды: на нём награда пересчитывается.
pub const fn is_reward_epoch_start(p: &Params, height: u64) -> bool {
    height.is_multiple_of(p.reward_epoch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::amount::COIN;
    use crate::params::MAINNET;

    #[test]
    fn starts_at_base() {
        assert_eq!(epoch_reward(&MAINNET, 0), 50 * COIN);
    }

    #[test]
    fn half_cap_halves_reward() {
        assert_eq!(epoch_reward(&MAINNET, MAINNET.supply_cap / 2), 25 * COIN);
    }

    #[test]
    fn rounds_down_to_step() {
        // remaining = CAP − 1 атом → curve чуть меньше 50 → вниз до 49.99.
        assert_eq!(epoch_reward(&MAINNET, 1), 4_999 * COIN / 100);
    }

    #[test]
    fn tail_floor_applies() {
        // Осталось 10 000 NXC: curve = 0.01, ниже хвоста → 0.6 (J-072).
        let circ = MAINNET.supply_cap - 10_000 * COIN;
        assert_eq!(epoch_reward(&MAINNET, circ), 6 * COIN / 10);
    }

    /// Награда выше хвоста ограничена остатком до лимита; ниже хвоста — никогда (J-073).
    #[test]
    fn block_reward_capped_by_remaining_but_not_below_tail() {
        let tail = MAINNET.tail_reward;
        assert_eq!(block_reward(&MAINNET, 5 * COIN, MAINNET.supply_cap - 2 * COIN), 2 * COIN, "выше хвоста — остаток");
        for left in [0, 1, 7, COIN / 20, COIN / 10] {
            assert_eq!(block_reward(&MAINNET, tail, MAINNET.supply_cap - left), tail, "у лимита — хвост");
        }
        assert_eq!(block_reward(&MAINNET, tail, MAINNET.supply_cap + 5), tail, "за лимитом — хвост");
        // Потолок 50.1 млн (J-074): у потолка — только остаток, выше — ничего.
        let ceiling = MAINNET.supply_cap + 100_000 * COIN;
        assert_eq!(block_reward(&MAINNET, tail, ceiling - COIN / 10), COIN / 10);
        assert_eq!(block_reward(&MAINNET, tail, ceiling), 0);
        assert_eq!(block_reward(&MAINNET, tail, ceiling + COIN), 0);
    }

    /// Регрессия J-003: награда эпохи держится 10 блоков, лимит перескакивать нельзя — кроме
    /// хвостовой награды (J-073): за лимит монеты выходят только на хвост.
    #[test]
    fn epoch_cannot_overshoot_cap() {
        let mut circ = MAINNET.supply_cap - 3 * COIN; // осталось 3 NXC, награда эпохи 5
        for _ in 0..MAINNET.reward_epoch {
            circ += block_reward(&MAINNET, 5 * COIN, circ);
        }
        // 3 NXC добираются первым блоком, дальше 9 блоков по хвосту.
        assert_eq!(circ, MAINNET.supply_cap + 9 * MAINNET.tail_reward);
    }

    /// Доплата из фонда — только когда до потолка нет места на хвост (J-075).
    #[test]
    fn fund_tops_up_only_at_ceiling() {
        let c = ceiling(&MAINNET);
        assert_eq!(ceiling_fund_payment(&MAINNET, c - COIN, 100 * COIN), 0, "место есть — фонд не платит");
        assert_eq!(ceiling_fund_payment(&MAINNET, c, 100 * COIN), 4 * COIN / 10);
        assert_eq!(ceiling_fund_payment(&MAINNET, c - COIN / 10, 100 * COIN), 3 * COIN / 10, "0.1 выпуском + 0.3 из фонда");
        assert_eq!(ceiling_fund_payment(&MAINNET, c, COIN / 100), COIN / 100, "не больше, чем в фонде");
    }

    #[test]
    fn epoch_boundaries() {
        assert!(is_reward_epoch_start(&MAINNET, 0));
        assert!(!is_reward_epoch_start(&MAINNET, 9));
        assert!(is_reward_epoch_start(&MAINNET, 10));
    }
}
