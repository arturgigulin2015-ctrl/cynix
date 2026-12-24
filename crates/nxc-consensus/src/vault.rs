//! Сейф с меняющимся составом (SPEC 2.6): сколько подписей нужно.

/// Правило подписей: `of == 0` — ровно `n` человек, иначе доля `n/of` от всех участников.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    pub n: u8,
    pub of: u8,
}

/// Знаменатель доли — не больше.
pub const MAX_PART: u8 = 100;

impl Rule {
    pub const fn valid(self) -> bool {
        self.n > 0 && (self.of == 0 || (self.of <= MAX_PART && self.n <= self.of))
    }

    /// Сколько подписей нужно при `members` участниках. Доля округляется вверх. Людей пока меньше,
    /// чем нужно подписей, — подписывают все: иначе первый участник не смог бы никого впустить.
    pub const fn need(self, members: u64) -> u64 {
        let want = if self.of == 0 { self.n as u64 } else { (members * self.n as u64).div_ceil(self.of as u64) };
        if want == 0 {
            1
        } else if want > members {
            members
        } else {
            want
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn need_for_counts_and_parts() {
        let need = |n, of, m: &[u64]| m.iter().map(|x| Rule { n, of }.need(*x)).collect::<Vec<_>>();
        assert_eq!(need(4, 0, &[1, 3, 4, 5, 1000]), [1, 3, 4, 4, 4]);
        assert_eq!(need(1, 2, &[1, 2, 3, 4, 5, 200]), [1, 1, 2, 2, 3, 100]);
        assert_eq!(need(1, 4, &[1, 4, 5, 8, 9]), [1, 1, 2, 2, 3]);
        assert_eq!(need(1, 1, &[1, 2, 7]), [1, 2, 7]);
        for (n, of, ok) in [(0, 0, false), (1, 0, true), (255, 0, true), (0, 2, false), (3, 2, false), (2, 2, true), (1, 100, true), (1, 101, false)] {
            assert_eq!(Rule { n, of }.valid(), ok, "{n}/{of}");
        }
    }
}
