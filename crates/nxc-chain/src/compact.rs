//! Компактная пересылка блока (J-031): заголовок, coinbase и короткие номера транзакций.
//! Транзакции у получателя уже лежат в мемпуле — блок собирается из него, недостающие
//! дозапрашиваются по номерам. Полный блок 1 МБ превращается в ~50 КБ.

use std::collections::HashMap;

use crate::block::{Block, Header};
use crate::mempool::Mempool;
use crate::tx::Tx;

/// Короткий номер транзакции: первые 8 байт её id.
pub type ShortId = [u8; 8];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactBlock {
    pub header: Header,
    pub coinbase: Tx,
    pub ids: Vec<ShortId>,
}

pub fn short_id(t: &Tx) -> ShortId {
    let mut s = [0; 8];
    s.copy_from_slice(&t.id()[..8]);
    s
}

impl CompactBlock {
    pub fn from_block(b: &Block) -> Self {
        let coinbase = b.txs.first().cloned().unwrap_or(Tx::Coinbase { chain_id: 0, height: 0, to: [0; 32], amount: 0 });
        let ids = b.txs.iter().skip(1).map(short_id).collect();
        Self { header: b.header, coinbase, ids }
    }

    /// Байт на проводе: заголовок + coinbase + 8 байт на транзакцию.
    pub fn size(&self) -> u64 {
        crate::block::HEADER_BYTES as u64 + self.coinbase.size() + 4 + 8 * self.ids.len() as u64
    }

    /// Собрать блок из мемпула. `Err` — позиции транзакций, которых нет (их дозапросить).
    pub fn reconstruct(&self, pool: &Mempool) -> Result<Block, Vec<usize>> {
        let known: HashMap<ShortId, &Tx> = pool.by_priority().map(|(_, t)| (short_id(t), t)).collect();
        let mut txs = vec![self.coinbase.clone()];
        let mut missing = Vec::new();
        for (i, id) in self.ids.iter().enumerate() {
            match known.get(id) {
                Some(t) => txs.push((*t).clone()),
                None => missing.push(i),
            }
        }
        if missing.is_empty() { Ok(Block { header: self.header, txs }) } else { Err(missing) }
    }

    /// Собрать блок, когда недостающие транзакции пришли отдельно (в порядке `missing`).
    pub fn fill(&self, pool: &Mempool, extra: &[Tx]) -> Option<Block> {
        let mut known: HashMap<ShortId, Tx> = pool.by_priority().map(|(_, t)| (short_id(t), t.clone())).collect();
        known.extend(extra.iter().map(|t| (short_id(t), t.clone())));
        let mut txs = vec![self.coinbase.clone()];
        for id in &self.ids {
            txs.push(known.get(id)?.clone());
        }
        Some(Block { header: self.header, txs })
    }
}
