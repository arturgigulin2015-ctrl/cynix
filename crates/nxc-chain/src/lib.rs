//! Цепь Cynix (этап 2): транзакции, блоки, мемпул, проверка блока, реорганизации.
//! Правила берутся из `nxc-consensus`, состояние — из `nxc-state`, хеши и подписи —
//! из `nxc-crypto`. Сеть (P2P) и проверка работы (PoW) — следующие крейты.

pub mod block;
pub mod chain;
pub mod compact;
pub mod mempool;
pub mod tx;

pub use block::{Block, Header};
pub use chain::{Accepted, BlockError, Chain, LIGHT_ALGO, NodeError, Pow, TxError};
pub use mempool::{Mempool, MempoolError};
pub use tx::{Auth, Multi, NodeOp, NodeTx, Transfer, Tx, VaultAct, VaultAuth};
