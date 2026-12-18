//! Заголовок и блок (SPEC 2.1), их байтовый формат, корень транзакций.
//!
//! ```text
//! заголовок (221 байт): version u32 | height u64 | prev_hash [32] | timestamp u64
//!   | target_rx [32] | target_kp [32] | tx_root [32] | state_root [32] | algo u8
//!   | nonce u64 | pow_extra [32]
//! блок: заголовок | число транзакций u32 | (длина u32 | байты транзакции)…
//! ```
//! Хеш блока — BLAKE3 заголовка. Проверка самой работы (RandomX / KawPoW) появится
//! в `nxc-pow`; до тех пор блок проверяется по всем остальным правилам.
//!
//! `tx_root`: лист `H(0x00 ‖ байты транзакции)`, узел `H(0x01 ‖ левый ‖ правый)`,
//! непарный последний узел поднимается выше без удвоения (удвоение позволяет
//! подделать блок с повторённой транзакцией — ошибка Bitcoin CVE-2012-2459).

use nxc_crypto::{Hash, hash, hash_parts};

use crate::tx::{COINBASE_BYTES, DecodeError, LEN_PREFIX, Reader, Tx};

pub const HEADER_BYTES: usize = 221;

/// Место в блоке под переводы: лимит минус заголовок, число транзакций и coinbase.
pub const fn tx_budget(max_block_bytes: u64) -> u64 {
    max_block_bytes - HEADER_BYTES as u64 - LEN_PREFIX - (LEN_PREFIX + COINBASE_BYTES)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub version: u32,
    pub height: u64,
    pub prev_hash: Hash,
    pub timestamp: u64,
    pub target_rx: [u8; 32],
    pub target_kp: [u8; 32],
    pub tx_root: Hash,
    pub state_root: Hash,
    pub algo: u8,
    pub nonce: u64,
    pub pow_extra: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub header: Header,
    pub txs: Vec<Tx>,
}

impl Header {
    pub fn encode(&self) -> [u8; HEADER_BYTES] {
        let mut b = [0; HEADER_BYTES];
        let mut at = 0;
        for part in [
            &self.version.to_le_bytes()[..],
            &self.height.to_le_bytes(),
            &self.prev_hash,
            &self.timestamp.to_le_bytes(),
            &self.target_rx,
            &self.target_kp,
            &self.tx_root,
            &self.state_root,
            &[self.algo],
            &self.nonce.to_le_bytes(),
            &self.pow_extra,
        ] {
            b[at..at + part.len()].copy_from_slice(part);
            at += part.len();
        }
        b
    }

    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Self {
            version: r.u32()?,
            height: r.u64()?,
            prev_hash: r.array()?,
            timestamp: r.u64()?,
            target_rx: r.array()?,
            target_kp: r.array()?,
            tx_root: r.array()?,
            state_root: r.array()?,
            algo: r.byte()?,
            nonce: r.u64()?,
            pow_extra: r.array()?,
        })
    }

    pub fn hash(&self) -> Hash {
        hash(&self.encode())
    }
}

impl Block {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = self.header.encode().to_vec();
        b.extend_from_slice(&(self.txs.len() as u32).to_le_bytes());
        for tx in &self.txs {
            let t = tx.encode();
            b.extend_from_slice(&(t.len() as u32).to_le_bytes());
            b.extend_from_slice(&t);
        }
        b
    }

    /// Разбор блока. `max_bytes` — лимит размера: больше — даже не разбираем.
    pub fn decode(bytes: &[u8], max_bytes: usize, max_memo: usize) -> Result<Self, DecodeError> {
        if bytes.len() > max_bytes {
            return Err(DecodeError::TrailingBytes);
        }
        let mut r = Reader(bytes);
        let header = Header::decode(&mut r)?;
        let count = r.u32()? as usize;
        // Каждая транзакция занимает минимум 4 байта длины — защита от огромного count.
        if count > r.0.len() / 4 {
            return Err(DecodeError::Truncated);
        }
        let mut txs = Vec::with_capacity(count);
        for _ in 0..count {
            let len = r.u32()? as usize;
            txs.push(Tx::decode(r.take(len)?, max_memo)?);
        }
        if !r.0.is_empty() {
            return Err(DecodeError::TrailingBytes);
        }
        Ok(Self { header, txs })
    }

    pub fn size(&self) -> u64 {
        HEADER_BYTES as u64 + LEN_PREFIX + self.body_bytes()
    }

    /// Байты транзакций с их длинами (то, что удаляется при обрезке истории).
    pub fn body_bytes(&self) -> u64 {
        self.txs.iter().map(|t| LEN_PREFIX + t.size()).sum::<u64>()
    }

    pub fn hash(&self) -> Hash {
        self.header.hash()
    }
}

pub fn tx_root(txs: &[Tx]) -> Hash {
    if txs.is_empty() {
        return [0; 32];
    }
    let mut level: Vec<Hash> = txs.iter().map(|t| hash_parts(&[&[0], &t.encode()])).collect();
    while level.len() > 1 {
        level = level
            .chunks(2)
            .map(|p| if p.len() == 2 { hash_parts(&[&[1], &p[0], &p[1]]) } else { p[0] })
            .collect();
    }
    level[0]
}

/// Путь Меркла от транзакции `index` до `tx_root` (соседи снизу вверх; где сосед
/// отсутствует — нечётный край поднимается как есть, без соседа).
pub fn tx_path(txs: &[Tx], index: usize) -> Vec<Hash> {
    let mut level: Vec<Hash> = txs.iter().map(|t| hash_parts(&[&[0], &t.encode()])).collect();
    let (mut i, mut path) = (index, Vec::new());
    while level.len() > 1 {
        if let Some(s) = level.get(i ^ 1) {
            path.push(*s);
        }
        level = level.chunks(2).map(|p| if p.len() == 2 { hash_parts(&[&[1], &p[0], &p[1]]) } else { p[0] }).collect();
        i /= 2;
    }
    path
}

/// Корень по транзакции `tx` на месте `index` из `count` и пути. `None` — путь не той длины.
pub fn root_from_path(tx: &[u8], index: u64, count: u64, path: &[Hash]) -> Option<Hash> {
    let (mut h, mut i, mut n, mut it) = (hash_parts(&[&[0], tx]), index, count, path.iter());
    while n > 1 {
        let sibling = i ^ 1;
        if sibling < n {
            let s = it.next()?;
            h = if i % 2 == 0 { hash_parts(&[&[1], &h, s]) } else { hash_parts(&[&[1], s, &h]) };
        }
        i /= 2;
        n = n.div_ceil(2);
    }
    it.next().is_none().then_some(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cb(i: u64) -> Tx {
        Tx::Coinbase { chain_id: 1, height: i, to: [0; 32], amount: i }
    }

    #[test]
    fn block_roundtrip() {
        let h = Header {
            version: 1 << 24,
            height: 5,
            prev_hash: [1; 32],
            timestamp: 99,
            target_rx: [2; 32],
            target_kp: [3; 32],
            tx_root: [4; 32],
            state_root: [5; 32],
            algo: 1,
            nonce: 7,
            pow_extra: [6; 32],
        };
        let b = Block { header: h, txs: vec![cb(1), cb(2)] };
        let bytes = b.encode();
        assert_eq!(bytes.len() as u64, b.size());
        assert_eq!(Block::decode(&bytes, 1_000_000, 256), Ok(b));
        assert!(Block::decode(&bytes, bytes.len() - 1, 256).is_err(), "больше лимита — не разбираем");
    }

    #[test]
    fn merkle_paths_rebuild_root() {
        for n in 1..=9u64 {
            let txs: Vec<Tx> = (0..n).map(cb).collect();
            for i in 0..n {
                let path = tx_path(&txs, i as usize);
                let tx = txs[i as usize].encode();
                assert_eq!(root_from_path(&tx, i, n, &path), Some(tx_root(&txs)), "n={n} i={i}");
                assert_ne!(root_from_path(&cb(99).encode(), i, n, &path), Some(tx_root(&txs)));
            }
        }
    }

    #[test]
    fn tx_root_no_duplicate_trick() {
        let (a, b, c) = (cb(1), cb(2), cb(3));
        assert_ne!(tx_root(&[a.clone(), b.clone(), c.clone()]), tx_root(&[a.clone(), b.clone(), c.clone(), c.clone()]));
        assert_ne!(tx_root(&[a.clone(), b.clone()]), tx_root(&[b, a]), "порядок важен");
    }
}
