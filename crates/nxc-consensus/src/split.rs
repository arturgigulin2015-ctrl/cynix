//! Распределение награды за блок. SPEC 4.1 (J-018).
//!
//! Награда: 12% узлы / 5% фонд (всегда) / 4% не выпускается / майнер — остаток (79%).
//! Комиссии распределяются в `fee.rs`.
//!
//! Остаток от целочисленного деления получает майнер: доли остальных считаются
//! вниз, майнеру — всё, что осталось. Сумма частей всегда равна входу (J-001).

use crate::params::Params;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RewardSplit {
    pub miner: u64,
    pub node_pool: u64,
    pub fund: u64,
    /// Не выпускается: `circulating_supply` на эту часть не растёт.
    pub unminted: u64,
}

impl RewardSplit {
    /// Сколько монет реально появляется в обращении.
    pub const fn minted(&self) -> u64 {
        self.miner + self.node_pool + self.fund
    }
}

fn pct(amount: u64, percent: u64) -> u64 {
    (u128::from(amount) * u128::from(percent) / 100) as u64
}

pub fn split_block_reward(p: &Params, reward: u64) -> RewardSplit {
    let node_pool = pct(reward, p.reward_node_percent);
    let fund = pct(reward, p.reward_fund_percent);
    let unminted = pct(reward, p.reward_unminted_percent);
    let miner = reward - node_pool - fund - unminted;
    RewardSplit { miner, node_pool, fund, unminted }
}

/// Выплата узлам в конце эпохи узлов (SPEC 4.3): пул делится поровну между узлами
/// с принятым ответом. Возвращает (каждому узлу, остаток в следующую эпоху).
/// Нет ответивших — весь пул переходит дальше.
pub const fn node_epoch_payout(pool: u64, nodes: u64) -> (u64, u64) {
    match nodes {
        0 => (0, pool),
        n => (pool / n, pool % n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::amount::COIN;
    use crate::params::MAINNET;

    #[test]
    fn base_reward_split_is_exact() {
        let s = split_block_reward(&MAINNET, 100 * COIN);
        assert_eq!(s, RewardSplit { miner: 79 * COIN, node_pool: 12 * COIN, fund: 5 * COIN, unminted: 4 * COIN });
        assert_eq!(s.minted(), 96 * COIN);
    }

    #[test]
    fn parts_always_sum_to_input() {
        for v in (0..1_000).chain([COIN - 1, COIN, 50 * COIN, u64::MAX / 200]) {
            let s = split_block_reward(&MAINNET, v);
            assert_eq!(s.miner + s.node_pool + s.fund + s.unminted, v);
        }
    }

    #[test]
    fn rounding_remainder_goes_to_miner() {
        // 7 атомов: узлы 0, фонд 0, невыпуск 0 → всё майнеру.
        assert_eq!(split_block_reward(&MAINNET, 7), RewardSplit { miner: 7, node_pool: 0, fund: 0, unminted: 0 });
        // 99 атомов: узлы 11, фонд 4, невыпуск 3, майнер 81.
        assert_eq!(split_block_reward(&MAINNET, 99), RewardSplit { miner: 81, node_pool: 11, fund: 4, unminted: 3 });
    }

    #[test]
    fn node_payout_equal_and_carries_rest() {
        assert_eq!(node_epoch_payout(100, 0), (0, 100), "некому раздать — всё дальше");
        assert_eq!(node_epoch_payout(100, 3), (33, 1));
        assert_eq!(node_epoch_payout(5, 10), (0, 5));
        for (pool, n) in [(7, 2), (1_000_003, 17), (u64::MAX, 7)] {
            let (each, rest) = node_epoch_payout(pool, n);
            assert_eq!(each * n + rest, pool);
        }
    }
}
