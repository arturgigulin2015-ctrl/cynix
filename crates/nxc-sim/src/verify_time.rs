//! Время проверки самого тяжёлого блока (TEST_PLAN, этап 2, п. 3).
//!
//! Состояние с 1 млн счетов, блок до отказа заполнен переводами от разных
//! отправителей (больше всего подписей на 1 МБ). Меряем на настоящей цепи:
//! приём транзакций в мемпул, сборку шаблона, разбор байтов и полную проверку блока
//! (заголовок, подписи, балансы, `state_root`).

use std::time::Instant;

use nxc_chain::{Accepted, Block, Chain, Transfer};
use nxc_consensus::algo::Algo;
use nxc_consensus::fee::required_fee;
use nxc_consensus::{COIN, Params};
use nxc_crypto::{Keypair, hash};
use nxc_state::{Account, Globals};

const BACKGROUND: u64 = 1_000_000;
const GENESIS: u64 = 1_700_000_000;
/// Во сколько раз слабое устройство (телефон, armv7) медленнее этого компьютера — оценка.
const WEAK_DEVICE_FACTOR: u128 = 10;

pub fn run(p: &Params) {
    let mut c = Chain::new(p.clone(), GENESIS);
    let t = Instant::now();
    for i in 0..BACKGROUND {
        c.state.set_account(hash(&i.to_le_bytes()), Account { balance: COIN, nonce: 0 });
    }
    let circ = 10_000_000 * COIN;
    c.state.set_globals(Globals { circulating: circ, ..c.state.globals });
    c.state.root();
    println!("Сеть: {}. Подготовка: {BACKGROUND} счетов за {} мс.", p.name, t.elapsed().as_millis());

    // Отправителей больше, чем влезет: блок заполнится до конца.
    let senders = p.max_block_bytes / nxc_chain::chain::MIN_TX_IN_BLOCK + 100;
    let keys: Vec<Keypair> = (0..senders)
        .map(|i| {
            let mut s = [0u8; 32];
            s[..8].copy_from_slice(&i.to_le_bytes());
            s[8] = 0xA5;
            Keypair::from_secret(&s)
        })
        .collect();
    for k in &keys {
        c.state.set_account(k.public(), Account { balance: 100 * COIN, nonce: 0 });
    }
    let txs: Vec<Transfer> = keys
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let amount = COIN + i as u64;
            let to = hash(&(i as u64 % BACKGROUND).to_le_bytes());
            Transfer::signed(k, p.chain_id, 0, required_fee(p, amount, nxc_chain::tx::TRANSFER_BASE_BYTES, circ), to, amount, vec![])
        })
        .collect();
    c.state.root();

    let t = Instant::now();
    for tx in txs {
        c.add_tx(tx).expect("транзакция валидна");
    }
    let accept = t.elapsed().as_millis();

    let ts = GENESIS + p.block_time_secs;
    let t = Instant::now();
    let block = c.template([9; 32], ts, Algo::assigned(1));
    let build = t.elapsed().as_millis();

    let bytes = block.encode();
    let t = Instant::now();
    let decoded = Block::decode(&bytes, p.max_block_bytes as usize, p.max_memo_bytes as usize).expect("блок разбирается");
    let decode = t.elapsed().as_millis();

    let t = Instant::now();
    let r = c.submit(decoded, ts);
    let verify = t.elapsed().as_millis();
    assert_eq!(r, Ok(Accepted::Extended), "тяжёлый блок должен пройти проверку");

    let n = block.txs.len() - 1;
    println!();
    println!("Блок: {n} переводов, {} байт (лимит {}).", bytes.len(), p.max_block_bytes);
    println!("{:>34} {:>10} {:>16}", "что", "мс", "телефон, мс ~");
    for (name, ms) in [
        ("приём транзакций в мемпул (все)", accept),
        ("сборка шаблона майнером", build),
        ("разбор байтов блока", decode),
        ("полная проверка блока", verify),
    ] {
        println!("{name:>34} {ms:>10} {:>16}", ms * WEAK_DEVICE_FACTOR);
    }
    let budget_ms = u128::from(p.block_time_secs) * 1_000;
    println!();
    println!(
        "ИТОГ: самый тяжёлый блок ({n} переводов, {} КБ) проверяется за {verify} мс — {}‰ от {} с; на телефоне ~{} мс ({}‰).",
        bytes.len() / 1_000,
        verify * 1_000 / budget_ms,
        p.block_time_secs,
        verify * WEAK_DEVICE_FACTOR,
        verify * WEAK_DEVICE_FACTOR * 1_000 / budget_ms
    );
}
