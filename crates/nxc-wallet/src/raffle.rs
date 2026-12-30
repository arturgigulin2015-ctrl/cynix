//! Розыгрыш к запуску (SPEC 3.9, J-158): кто участвует и кого выбирает сид. Чистый расчёт: один и тот же
//! для сервера, тестов и всех, кто проверяет. Страница повторяет его сама (`app.ts`, `raffleDraw`).

use std::collections::BTreeMap;

use nxc_consensus::params::{RAFFLE_MAX, RAFFLE_MIN, RAFFLE_PRIZES, RAFFLE_UNLOCK};
use nxc_crypto::{PublicKey, sha256};
use nxc_state::Lock;

/// Адрес розыгрыша: первый хеш строки с номером, который похож на ключ. Секрета к нему нет ни у кого.
pub fn key() -> PublicKey {
    (0u8..=255).map(|i| sha256(&[&b"cynix-raffle"[..], &[i]].concat())).find(nxc_crypto::is_key).expect("каждый второй хеш подходит")
}

/// Этот замок — запись на розыгрыш.
pub fn counts(l: &Lock) -> bool {
    l.to == key() && l.until == RAFFLE_UNLOCK && l.amount >= RAFFLE_MIN && nxc_crypto::is_key(&l.hash)
}

/// Сектора колеса: ключ основной сети и сумма его замков, по возрастанию ключа.
/// Больше `RAFFLE_MAX` не бывает: остаются самые крупные.
pub fn sectors<'a>(locks: impl IntoIterator<Item = &'a Lock>) -> Vec<(PublicKey, u64)> {
    let mut m = BTreeMap::<PublicKey, u64>::new();
    for l in locks.into_iter().filter(|l| counts(l)) {
        *m.entry(l.hash).or_default() += l.amount;
    }
    let mut v: Vec<_> = m.into_iter().collect();
    v.sort_by_key(|(k, a)| (std::cmp::Reverse(*a), *k));
    v.truncate(RAFFLE_MAX);
    v.sort();
    v
}

/// Номера секторов-победителей по местам. Для места `n` (1, 2, 3) первые 8 байт SHA-256(сид ‖ n) — точка
/// на колесе; сектор победителя убирается, остальные занимают всё колесо.
pub fn draw(seed: &[u8; 32], sectors: &[(PublicKey, u64)]) -> Vec<usize> {
    let mut left: Vec<usize> = (0..sectors.len()).collect();
    let mut won = Vec::new();
    for place in 1..=RAFFLE_PRIZES.len().min(sectors.len()) as u8 {
        let h = sha256(&[&seed[..], &[place]].concat());
        let point = u64::from_be_bytes(h[..8].try_into().expect("8 байт"));
        let total: u128 = left.iter().map(|i| u128::from(sectors[*i].1)).sum();
        let mut at = (u128::from(point) * total) >> 64;
        let i = left.iter().position(|i| {
            let a = u128::from(sectors[*i].1);
            let here = at < a;
            at = at.saturating_sub(a);
            here
        });
        won.push(left.remove(i.expect("точка всегда внутри колеса")));
    }
    won
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_consensus::COIN;
    use nxc_crypto::Keypair;

    fn main_key(i: u8) -> PublicKey {
        Keypair::from_secret(&[i; 32]).public()
    }

    #[test]
    fn only_raffle_locks_count_and_add_up() {
        let l = |i: u8, amount| Lock { owner: [i; 32], to: key(), amount, hash: main_key(i), until: RAFFLE_UNLOCK };
        let bad = [
            Lock { to: main_key(9), ..l(1, COIN) },
            Lock { until: RAFFLE_UNLOCK - 1, ..l(1, COIN) },
            Lock { amount: RAFFLE_MIN - 1, ..l(1, COIN) },
        ];
        assert!(sectors(&bad).is_empty());
        let s = sectors(&[l(1, COIN), l(2, 5 * COIN), l(1, 2 * COIN)]);
        assert_eq!(s.iter().find(|x| x.0 == main_key(1)).unwrap().1, 3 * COIN);
        assert!(s.len() == 2 && s[0].0 < s[1].0);
        let many: Vec<_> = (1..=120).map(|i| l(i, u64::from(i) * COIN)).collect();
        let s = sectors(&many);
        assert!(s.len() == RAFFLE_MAX && s.iter().all(|x| x.1 > 20 * COIN));
    }

    /// Шанс равен доле монет, места не повторяются, участников меньше трёх — мест столько же.
    #[test]
    fn chance_follows_the_share() {
        let s: Vec<_> = [(1u8, 70), (2, 20), (3, 10)].map(|(i, a)| ([i; 32], a * COIN)).to_vec();
        let mut first = [0u32; 3];
        for i in 0..10_000u32 {
            let w = draw(&sha256(&i.to_le_bytes()), &s);
            first[w[0]] += 1;
            assert!(w.len() == 3 && w[0] != w[1] && w[1] != w[2] && w[0] != w[2]);
        }
        assert!((6_800..7_200).contains(&first[0]) && (1_850..2_150).contains(&first[1]) && (880..1_120).contains(&first[2]), "{first:?}");
        assert_eq!((draw(&[7; 32], &s[..1]), draw(&[7; 32], &[])), (vec![0], vec![]));
        // Тот же ответ обязана дать страница (`raffleDraw` в app.ts).
        assert_eq!(draw(&[7; 32], &s).len(), 3);
    }
}
