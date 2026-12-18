//! Вес блока и цепи. SPEC 3.1.
//!
//! ```text
//! weight(b) = isqrt(D_rx · D_kp)
//! ```
//! `D_rx`, `D_kp` — сложности обоих алгоритмов из заголовка блока (ожидаемое число хешей).
//! Это геометрическое среднее работ двух алгоритмов: оно не зависит от того, в каких
//! единицах считаются хеши каждого алгоритма. Вес считается по `D`, а не по 256-битному
//! target: `work(target) = 2^256 / (target + 1)` при `target = (2^256 − 1) / D` равен `D`
//! с точностью до округления, а через `D` не нужна 256-битная арифметика (J-014).
//!
//! Произведение `D_rx · D_kp` до 2^192 не помещается в `u128`, поэтому оно считается
//! как пара `(старшие, младшие)` 128 бит, а корень — двоичным поиском.
//!
//! Атакующему, у которого есть только один алгоритм, вес не помогает: алгоритм назначается
//! по высоте (SPEC 2.1), и каждый второй блок он может найти только через запасной выход
//! (SPEC 3.2). Проверено симулятором `nxc-sim chainwork` (J-015, J-016).

/// `a · b` как `(старшие 128 бит, младшие 128 бит)`.
const fn mul_wide(a: u128, b: u128) -> (u128, u128) {
    const LOW: u128 = u64::MAX as u128;
    let (a_hi, a_lo) = (a >> 64, a & LOW);
    let (b_hi, b_lo) = (b >> 64, b & LOW);
    let lo_lo = a_lo * b_lo;
    let hi_lo = a_hi * b_lo;
    let lo_hi = a_lo * b_hi;
    let hi_hi = a_hi * b_hi;
    // Средние части, сложенные с переносом из младших 64 бит.
    let mid = (lo_lo >> 64) + (hi_lo & LOW) + (lo_hi & LOW);
    let lo = (lo_lo & LOW) | (mid << 64);
    let hi = hi_hi + (hi_lo >> 64) + (lo_hi >> 64) + (mid >> 64);
    (hi, lo)
}

/// Целый корень вниз из `a · b`: наибольшее `r`, при котором `r² ≤ a · b`.
pub fn isqrt_product(a: u128, b: u128) -> u128 {
    let target = mul_wide(a, b);
    // Корень из числа < 2^256 меньше 2^128, а корень из a·b не больше max(a, b).
    let (mut lo, mut hi) = (0u128, a.max(b));
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if mul_wide(mid, mid) <= target {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// Вес одного блока по сложностям обоих алгоритмов из его заголовка.
pub fn block_weight(d_rx: u128, d_kp: u128) -> u128 {
    isqrt_product(d_rx, d_kp)
}

/// Вес цепи после добавления блока. При `D ≤ 2^96` переполнение возможно только
/// через 2^32 блоков (~16 000 лет); на всякий случай сумма насыщается, а не переполняется.
pub const fn add_weight(chain: u128, block: u128) -> u128 {
    chain.saturating_add(block)
}

/// Target по сложности (SPEC 2.1, 3.1): `⌊(2^256 − 1) / D⌋`, 32 байта big-endian.
/// Хеш блока (как число big-endian) должен быть ≤ target. `D = 0` считается как 1.
pub fn target_from_difficulty(difficulty: u128) -> [u8; 32] {
    let d = difficulty.max(1);
    let mut q = [0u8; 32];
    let mut r: u128 = 0;
    // Делимое — 256 единичных битов: деление столбиком по одному биту.
    for i in 0..256 {
        let carry = r >> 127;
        r = (r << 1) | 1;
        if carry == 1 || r >= d {
            r = r.wrapping_sub(d);
            q[i / 8] |= 0x80 >> (i % 8);
        }
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mul_wide_matches_known_values() {
        assert_eq!(mul_wide(0, u128::MAX), (0, 0));
        assert_eq!(mul_wide(3, 7), (0, 21));
        assert_eq!(mul_wide(1 << 64, 1 << 64), (1, 0));
        // (2^128 − 1)² = 2^256 − 2^129 + 1
        assert_eq!(mul_wide(u128::MAX, u128::MAX), (u128::MAX - 1, 1));
        // 2^96 · 2^96 = 2^192
        assert_eq!(mul_wide(1 << 96, 1 << 96), (1 << 64, 0));
    }

    #[test]
    fn isqrt_exact_and_rounded_down() {
        assert_eq!(isqrt_product(0, 5), 0);
        assert_eq!(isqrt_product(1, 1), 1);
        assert_eq!(isqrt_product(4, 9), 6);
        assert_eq!(isqrt_product(5, 7), 5); // √35 = 5.9…
        assert_eq!(isqrt_product(1 << 96, 1 << 96), 1 << 96);
        assert_eq!(isqrt_product(u128::MAX, u128::MAX), u128::MAX);
        // 10^4·120 и 10^8·120 — стартовые сложности RandomX и KawPoW в симуляторе.
        assert_eq!(isqrt_product(1_200_000, 12_000_000_000), 120_000_000);
    }

    #[test]
    fn isqrt_is_floor_near_squares() {
        let r: u128 = (1 << 90) + 12_345;
        let sq = mul_wide(r, r);
        assert_eq!(sq.0 >> 64, 0, "r² < 2^192, проверка в пределах потолка D");
        // r² − 1 = r · r − 1: берём a = r − 1, b = r + 1 → (r−1)(r+1) = r² − 1.
        assert_eq!(isqrt_product(r - 1, r + 1), r - 1);
        assert_eq!(isqrt_product(r, r), r);
    }

    #[test]
    fn weight_is_symmetric_and_monotone() {
        assert_eq!(block_weight(1_000, 9_000_000), block_weight(9_000_000, 1_000));
        assert!(block_weight(1_001, 9_000_000) >= block_weight(1_000, 9_000_000));
        // Рост одной сложности в 4 раза удваивает вес.
        assert_eq!(block_weight(4_000, 9_000_000), 2 * block_weight(1_000, 9_000_000));
    }

    #[test]
    fn chain_weight_saturates() {
        assert_eq!(add_weight(10, 5), 15);
        assert_eq!(add_weight(u128::MAX - 1, 5), u128::MAX);
    }

    #[test]
    fn target_is_inverse_of_difficulty() {
        assert_eq!(target_from_difficulty(1), [0xff; 32]);
        assert_eq!(target_from_difficulty(0), [0xff; 32]);
        let mut half = [0xff; 32];
        half[0] = 0x7f;
        assert_eq!(target_from_difficulty(2), half);
        // 2^128: target = 2^128 − 1 → старшие 16 байт нули, младшие — 0xff.
        let t = target_from_difficulty(u128::MAX);
        assert_eq!(t[..15], [0; 15]);
        assert_eq!(t[15], 1, "⌊(2^256−1)/(2^128−1)⌋ = 2^128 + 1");
        assert_eq!(t[31], 1);
        // Больше сложность — меньше target.
        assert!(target_from_difficulty(1_000) > target_from_difficulty(1_001));
    }
}
