//! Только regtest: полные блоки для проверки сети под нагрузкой (J-039).
//! `--test-funds` — при запуске пополнить тестовые счета (у всех узлов одинаково);
//! `--fill-blocks N` — выпустить N полных блоков из переводов этих счетов.

use nxc_chain::chain::MIN_TX_IN_BLOCK;
use nxc_chain::tx::TRANSFER_BASE_BYTES;
use nxc_chain::{Chain, Transfer};
use nxc_consensus::fee::required_fee;
use nxc_consensus::{COIN, Params};
use nxc_crypto::{Keypair, hash};
use nxc_state::Account;

fn keys(p: &Params) -> Vec<Keypair> {
    (0..p.max_block_bytes / MIN_TX_IN_BLOCK)
        .map(|i| {
            let mut s = [0u8; 32];
            s[..8].copy_from_slice(&i.to_le_bytes());
            s[9] = 0x10;
            Keypair::from_secret(&s)
        })
        .collect()
}

pub fn fund(c: &mut Chain, p: &Params) {
    for k in keys(p) {
        c.state.set_account(k.public(), Account { balance: 1_000 * COIN, nonce: 0 });
    }
}

/// Наполнить мемпул переводами на один полный блок.
pub fn fill_mempool(c: &mut Chain, p: &Params, round: u64) {
    let circ = c.state.globals.circulating;
    for (i, k) in keys(p).iter().enumerate() {
        let nonce = c.state.account(&k.public()).nonce;
        let to = hash(&(i as u64 + round).to_le_bytes());
        let t = Transfer::signed(k, p.chain_id, nonce, required_fee(p, COIN, TRANSFER_BASE_BYTES, circ), to, COIN, vec![]);
        let _ = c.add_tx(t);
    }
}
