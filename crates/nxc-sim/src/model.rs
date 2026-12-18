//! Общая модель сети для сценариев: генератор и поиск блока. Всё в целых числах.
//!
//! Поиск блока: каждую секунду блок выбранного алгоритма находится с вероятностью H/D
//! (H — хешрейт алгоритма, D — сложность). Алгоритм блока — `Algo::assigned(высота)`
//! из консенсуса (SPEC 2.1). Генератор — детерминированный xorshift.

/// Детерминированный генератор: один и тот же прогон при одном seed.
pub struct Rng(pub u64);

pub const SEED: u64 = 0x9E37_79B9_7F4A_7C15;

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// `true` с вероятностью `percent` %.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

/// Базовый хешрейт, H/s: при нём стартовая сложность даёт ровно 120 с на блок.
pub const BASE_RX: u128 = 10_000;
pub const BASE_KP: u128 = 100_000_000;

/// Секунд до находки блока: испытания по секунде с вероятностью H/D.
pub fn solve_seconds(rng: &mut Rng, hashrate: u128, difficulty: u128) -> i64 {
    solve_seconds_capped(rng, hashrate, difficulty, i64::MAX).expect("без предела блок всегда находится")
}

/// То же, но `None`, если блок не найден за `cap` секунд (сеть встала).
pub fn solve_seconds_capped(rng: &mut Rng, hashrate: u128, difficulty: u128, cap: i64) -> Option<i64> {
    if hashrate >= difficulty {
        return Some(1);
    }
    // Порог в 64-битной шкале: P(успех за секунду) = threshold / 2^64.
    let threshold = ((hashrate << 64) / difficulty) as u64;
    let mut secs = 1;
    while rng.next() >= threshold {
        secs += 1;
        if secs > cap {
            return None;
        }
    }
    Some(secs)
}
