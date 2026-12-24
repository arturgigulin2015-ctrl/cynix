//! Мемпул — очередь транзакций, ещё не попавших в блок (SPEC 2.4).
//!
//! - Порядок: комиссия за байт по убыванию, при равной — кто пришёл раньше (J-029:
//!   блок ограничен байтами, поэтому майнеру выгоднее плата за байт).
//! - Лимит по размеру (`mempool_max_bytes`). При переполнении вытесняется транзакция
//!   с наименьшей платой за байт; новая с платой не выше самой дешёвой — не принимается.
//! - Подсказка кошельку (`fee_to_enter`): какая комиссия обгонит очередь на один блок.
//! - Одна транзакция на пару (отправитель, nonce): новая заменяет старую, только если
//!   комиссия строго больше.
//!
//! Мемпул не проверяет подписи и балансы — это делает цепь перед `insert`.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use nxc_crypto::{Hash, PublicKey};

use crate::tx::Tx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MempoolError {
    /// Такая транзакция уже есть.
    Duplicate,
    /// Есть транзакция с тем же nonce и не меньшей комиссией.
    NonceTaken,
    /// Мемпул полон, а комиссия не выше самой дешёвой в нём.
    FeeTooLowWhenFull,
}

struct Entry {
    tx: Tx,
    from: PublicKey,
    nonce: u64,
    fee: u64,
    size: u64,
    seq: u64,
    rate: u128,
}

/// Плата за байт в миллионных долях атома.
fn rate(fee: u64, size: u64) -> u128 {
    u128::from(fee) * 1_000_000 / u128::from(size.max(1))
}

type Key = (Reverse<u128>, u64, Hash);

pub struct Mempool {
    max_bytes: u64,
    bytes: u64,
    seq: u64,
    entries: HashMap<Hash, Entry>,
    order: BTreeSet<Key>,
    by_sender: HashMap<PublicKey, BTreeMap<u64, Hash>>,
    /// Сколько транзакций вытеснено за всё время (для отчётов).
    pub evicted: u64,
}

impl Mempool {
    pub fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            bytes: 0,
            seq: 0,
            entries: HashMap::new(),
            order: BTreeSet::new(),
            by_sender: HashMap::new(),
            evicted: 0,
        }
    }

    /// Сколько транзакций отправителя ждёт в очереди.
    pub fn count_from(&self, sender: &PublicKey) -> usize {
        self.by_sender.get(sender).map_or(0, BTreeMap::len)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn contains(&self, id: &Hash) -> bool {
        self.entries.contains_key(id)
    }

    pub fn get(&self, id: &Hash) -> Option<&Tx> {
        self.entries.get(id).map(|e| &e.tx)
    }

    /// Подписанная транзакция (перевод или транзакция узла); coinbase — `Duplicate`.
    pub fn insert(&mut self, tx: impl Into<Tx>) -> Result<Hash, MempoolError> {
        let tx = tx.into();
        let Some((from, nonce, fee)) = tx.signer() else { return Err(MempoolError::Duplicate) };
        let (id, size) = (tx.id(), tx.size());
        let r = rate(fee, size);
        if self.entries.contains_key(&id) {
            return Err(MempoolError::Duplicate);
        }
        if let Some(old) = self.by_sender.get(&from).and_then(|m| m.get(&nonce)).copied() {
            if self.entries[&old].fee >= fee {
                return Err(MempoolError::NonceTaken);
            }
            self.remove(&old);
        }
        while self.bytes + size > self.max_bytes {
            let Some(&(Reverse(lowest), _, victim)) = self.order.last() else { break };
            if r <= lowest {
                return Err(MempoolError::FeeTooLowWhenFull);
            }
            self.remove(&victim);
            self.evicted += 1;
        }
        self.seq += 1;
        self.order.insert((Reverse(r), self.seq, id));
        self.by_sender.entry(from).or_default().insert(nonce, id);
        self.bytes += size;
        self.entries.insert(id, Entry { tx, from, nonce, fee, size, seq: self.seq, rate: r });
        Ok(id)
    }

    pub fn remove(&mut self, id: &Hash) -> Option<Tx> {
        let e = self.entries.remove(id)?;
        self.order.remove(&(Reverse(e.rate), e.seq, *id));
        if let Some(m) = self.by_sender.get_mut(&e.from) {
            m.remove(&e.nonce);
            if m.is_empty() {
                self.by_sender.remove(&e.from);
            }
        }
        self.bytes -= e.size;
        Some(e.tx)
    }

    /// Убрать транзакции отправителя с nonce меньше `next_nonce` (уже не пройдут).
    pub fn drop_stale(&mut self, sender: &PublicKey, next_nonce: u64) {
        let stale: Vec<Hash> =
            self.by_sender.get(sender).map(|m| m.range(..next_nonce).map(|(_, id)| *id).collect()).unwrap_or_default();
        for id in stale {
            self.remove(&id);
        }
    }

    /// Комиссия, с которой транзакция размером `size` встанет впереди очереди на один
    /// блок (`block_bytes`). `None` — очередь меньше блока, хватит обязательной комиссии.
    /// Кошелёк предлагает `max(обязательная, это)` — так мелкий платёж обгоняет спам.
    pub fn fee_to_enter(&self, block_bytes: u64, size: u64) -> Option<u64> {
        let mut used = 0;
        for (_, _, id) in &self.order {
            let e = &self.entries[id];
            used += e.size;
            if used > block_bytes {
                let fee = (e.rate + 1) * u128::from(size.max(1)) / 1_000_000 + 1;
                return Some(u64::try_from(fee).unwrap_or(u64::MAX));
            }
        }
        None
    }

    /// Транзакции в порядке приоритета: плата за байт по убыванию, затем порядок прихода.
    pub fn by_priority(&self) -> impl Iterator<Item = (Hash, &Tx)> {
        self.order.iter().map(|(_, _, id)| (*id, &self.entries[id].tx))
    }

    /// Следующая по nonce транзакция отправителя, если она есть.
    pub fn by_sender_nonce(&self, sender: &PublicKey, nonce: u64) -> Option<(Hash, &Tx)> {
        let id = *self.by_sender.get(sender)?.get(&nonce)?;
        Some((id, &self.entries[&id].tx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tx::Transfer;

    fn tx(from: u8, nonce: u64, fee: u64) -> Transfer {
        Transfer { chain_id: 1, from: [from; 32], nonce, fee, to: [0; 32], amount: 1, memo: vec![], auth: crate::Auth::Key([0; 64]) }
    }

    #[test]
    fn priority_fee_then_arrival() {
        let mut m = Mempool::new(1_000_000);
        m.insert(tx(1, 0, 5)).unwrap();
        m.insert(tx(2, 0, 9)).unwrap();
        m.insert(tx(3, 0, 5)).unwrap();
        let order: Vec<u8> = m.by_priority().map(|(_, t)| t.signer().unwrap().0[0]).collect();
        assert_eq!(order, vec![2, 1, 3]);
    }

    #[test]
    fn priority_is_per_byte() {
        let mut m = Mempool::new(1_000_000);
        let mut long = tx(1, 0, 30);
        long.memo = vec![0; 256]; // 415 байт: 30 / 415 меньше, чем 20 / 159
        m.insert(long).unwrap();
        m.insert(tx(2, 0, 20)).unwrap();
        assert_eq!(m.by_priority().next().unwrap().1.signer().unwrap().0[0], 2);
    }

    #[test]
    fn wallet_hint_beats_the_queue() {
        let mut m = Mempool::new(10_000_000);
        assert_eq!(m.fee_to_enter(159 * 10, 159), None, "очередь пустая");
        for i in 0..20u8 {
            m.insert(tx(i, 0, 100)).unwrap();
        }
        let hint = m.fee_to_enter(159 * 10, 159).expect("очередь длиннее блока");
        assert!(hint > 100);
        m.insert(tx(200, 0, hint)).unwrap();
        assert_eq!(m.by_priority().next().unwrap().1.signer().unwrap().0[0], 200, "с подсказкой — первым");
    }

    #[test]
    fn evicts_cheapest_when_full() {
        let mut m = Mempool::new(159 * 3);
        for i in 0..3 {
            m.insert(tx(i, 0, 10 + u64::from(i))).unwrap();
        }
        assert_eq!(m.insert(tx(9, 0, 10)), Err(MempoolError::FeeTooLowWhenFull), "не дороже самой дешёвой");
        m.insert(tx(9, 0, 50)).unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m.evicted, 1);
        assert!(m.by_priority().all(|(_, t)| t.signer().unwrap().2 > 10), "вытеснена самая дешёвая");
        assert_eq!(m.bytes(), 159 * 3);
    }

    #[test]
    fn same_nonce_replaced_only_by_higher_fee() {
        let mut m = Mempool::new(1_000_000);
        m.insert(tx(1, 0, 10)).unwrap();
        assert_eq!(m.insert(tx(1, 0, 10)), Err(MempoolError::Duplicate));
        let mut same_fee = tx(1, 0, 10);
        same_fee.amount = 2;
        assert_eq!(m.insert(same_fee), Err(MempoolError::NonceTaken));
        m.insert(tx(1, 0, 11)).unwrap();
        assert_eq!(m.len(), 1);
        m.insert(tx(1, 1, 1)).unwrap();
        m.drop_stale(&[1; 32], 1);
        assert_eq!(m.len(), 1);
        assert_eq!(m.by_priority().next().unwrap().1.signer().unwrap().1, 1);
    }
}
