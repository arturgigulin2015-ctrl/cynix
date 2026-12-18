//! Залог полного узла. SPEC 4.2: `NODE_BOND(h) = max(BOND_MULTIPLE × reward(h), MIN_BOND)`.
//! Залог фиксируется при регистрации и возвращается в той же сумме.
//! Множитель 100, а не 2 (J-025): при 2 залог окупался за дни, узлов стало бы ~139 тыс.

use crate::params::Params;

pub fn node_bond(p: &Params, reward: u64) -> u64 {
    reward.saturating_mul(p.bond_reward_multiple).max(p.min_bond)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::amount::COIN;
    use crate::params::MAINNET;

    #[test]
    fn hundred_rewards_with_floor() {
        assert_eq!(node_bond(&MAINNET, 50 * COIN), 5_000 * COIN, "старт: 100 × 50");
        assert_eq!(node_bond(&MAINNET, 5 * COIN), 500 * COIN);
        assert_eq!(node_bond(&MAINNET, COIN / 10), 10 * COIN, "хвост 0.1 × 100 = нижняя граница");
        assert_eq!(node_bond(&MAINNET, COIN / 100), 10 * COIN);
        assert_eq!(node_bond(&MAINNET, 0), 10 * COIN);
        assert_eq!(node_bond(&MAINNET, u64::MAX), u64::MAX, "без переполнения");
    }
}
