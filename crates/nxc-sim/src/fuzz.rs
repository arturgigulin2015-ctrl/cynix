//! Случайные и испорченные данные (TEST_PLAN, этап 2, п. 7) — встроенный fuzzing.
//!
//! 1. Случайные байты в разбор транзакции и блока: узел не должен упасть.
//! 2. Настоящая подписанная транзакция с испорченным байтом: если она разобралась,
//!    подпись обязана не сойтись.
//! 3. Настоящий блок с испорченным байтом — в цепь: блок должен быть отвергнут,
//!    узел не должен упасть. Исключение — поля, которые майнер выбирает сам: биты
//!    голосования, метка времени, `nonce`, `pow_extra`. Такой блок может быть валидным;
//!    от подделки его защищает работа (PoW, `nxc-pow`), которой ещё нет. Считаются отдельно.
//!
//! Генератор детерминированный: один и тот же прогон даёт один и тот же результат.

use std::panic::{AssertUnwindSafe, catch_unwind};

use nxc_chain::block::HEADER_BYTES;
use nxc_chain::{Accepted, Block, Chain, Transfer, Tx};
use nxc_consensus::algo::Algo;
use nxc_consensus::{COIN, Params};
use nxc_crypto::Keypair;

use crate::model::{Rng, SEED};

const RANDOM_INPUTS: u64 = 300_000;
const TX_MUTATIONS: u64 = 100_000;
const BLOCK_MUTATIONS: u64 = 3_000;
const GENESIS: u64 = 1_700_000_000;
/// Байты заголовка, которые майнер выбирает сам: биты голосования (0–2), метка (44–51),
/// nonce и pow_extra (181–220).
fn miner_field(i: usize) -> bool {
    i < 3 || (44..52).contains(&i) || (181..HEADER_BYTES).contains(&i)
}

pub fn run(p: &Params) {
    std::panic::set_hook(Box::new(|_| {}));
    let mut rng = Rng(SEED ^ 0xF022);
    let (max_block, max_memo) = (p.max_block_bytes as usize, p.max_memo_bytes as usize);
    println!("Сеть: {}. Генератор детерминированный, падение узла = ошибка.", p.name);
    println!();

    // 1. Случайные байты.
    let mut panics = 0u64;
    let mut parsed = 0u64;
    for i in 0..RANDOM_INPUTS {
        let len = (rng.next() % 600) as usize;
        let mut bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        // Половине входов даём правдоподобное начало, чтобы разбор заходил глубже.
        if i % 2 == 0 && bytes.len() > 5 {
            bytes[..4].copy_from_slice(&p.chain_id.to_le_bytes());
            bytes[4] = (rng.next() % 2) as u8;
        }
        match catch_unwind(|| (Tx::decode(&bytes, max_memo).is_ok(), Block::decode(&bytes, max_block, max_memo).is_ok())) {
            Ok((a, b)) => parsed += u64::from(a || b),
            Err(_) => panics += 1,
        }
    }
    println!("Случайные байты: {RANDOM_INPUTS} входов, разобралось {parsed}, падений {panics}.");

    // 2. Испорченная подписанная транзакция.
    let key = Keypair::from_secret(&[3; 32]);
    let good = Tx::Transfer(Transfer::signed(&key, p.chain_id, 5, p.min_fee, [8; 32], COIN, b"memo".to_vec()));
    let good_bytes = good.encode();
    let (mut tx_panics, mut forged, mut decoded) = (0u64, 0u64, 0u64);
    for _ in 0..TX_MUTATIONS {
        let bytes = mutate(&mut rng, &good_bytes);
        match catch_unwind(|| Tx::decode(&bytes, max_memo)) {
            Err(_) => tx_panics += 1,
            Ok(Ok(Tx::Transfer(t))) => {
                decoded += 1;
                if Some(&t) != good.as_transfer() && t.signature_ok() {
                    forged += 1;
                }
            }
            Ok(_) => {}
        }
    }
    println!("Испорченная транзакция: {TX_MUTATIONS} вариантов, разобралось {decoded}, подпись сошлась у изменённой {forged}, падений {tx_panics}.");

    // 3. Испорченный блок в цепь.
    let (mut chain, block) = chain_with_next_block(p);
    let block_bytes = block.encode();
    let now = block.header.timestamp;
    let (mut b_panics, mut accepted_bad, mut pow_only, mut rejected) = (0u64, 0u64, 0u64, 0u64);
    for _ in 0..BLOCK_MUTATIONS {
        let bytes = mutate(&mut rng, &block_bytes);
        let only_pow = bytes.len() == block_bytes.len()
            && bytes.iter().zip(&block_bytes).enumerate().all(|(i, (a, b))| a == b || miner_field(i));
        if only_pow {
            pow_only += 1;
            continue;
        }
        let r = catch_unwind(AssertUnwindSafe(|| {
            Block::decode(&bytes, max_block, max_memo).map(|b| chain.submit(b, now))
        }));
        match r {
            Err(_) => b_panics += 1,
            Ok(Ok(Ok(Accepted::Extended))) if bytes != block_bytes => {
                accepted_bad += 1;
                (chain, _) = chain_with_next_block(p);
            }
            _ => rejected += 1,
        }
    }
    // Настоящий блок после всех испорченных по-прежнему принимается.
    let still_ok = chain.submit(block, now) == Ok(Accepted::Extended);
    let _ = std::panic::take_hook();
    println!(
        "Испорченный блок: {BLOCK_MUTATIONS} вариантов, отвергнуто {rejected}, принято испорченных {accepted_bad}, падений {b_panics}; только поля майнера — {pow_only} (их защитит PoW, nxc-pow)."
    );
    println!("Настоящий блок после всех испорченных: {}.", if still_ok { "принят" } else { "НЕ ПРИНЯТ" });

    let total_panics = panics + tx_panics + b_panics;
    println!();
    println!(
        "ИТОГ: падений узла {total_panics} из {} входов; изменённых транзакций с верной подписью {forged}; принято испорченных блоков {accepted_bad}.",
        RANDOM_INPUTS + TX_MUTATIONS + BLOCK_MUTATIONS
    );
    println!(
        "ИТОГ: настоящий блок после испорченных копий {}.",
        if still_ok { "принимается (испорченная копия его не блокирует)" } else { "НЕ принимается — ошибка" }
    );
    assert!(total_panics == 0 && forged == 0 && accepted_bad == 0 && still_ok, "fuzzing нашёл ошибку");
}

/// Цепь из нескольких блоков с переводом и следующий настоящий блок к ней.
fn chain_with_next_block(p: &Params) -> (Chain, Block) {
    let mut c = Chain::new(p.clone(), GENESIS);
    let miner = Keypair::from_secret(&[1; 32]);
    let mut ts = GENESIS;
    let mut mine = |c: &mut Chain, to: [u8; 32]| {
        ts += p.block_time_secs;
        let b = c.template(to, ts, Algo::assigned(c.height() + 1));
        c.submit(b, ts).expect("блок валиден");
    };
    for _ in 0..=p.coinbase_maturity {
        mine(&mut c, miner.public());
    }
    let t = Transfer::signed(&miner, p.chain_id, 0, p.min_fee * 100, [2; 32], COIN, b"fuzz".to_vec());
    c.add_tx(t).expect("перевод валиден");
    ts += p.block_time_secs;
    let next = c.template([9; 32], ts, Algo::assigned(c.height() + 1));
    (c, next)
}

/// Порча: 1–3 случайных байта, иногда обрезка или лишний хвост.
fn mutate(rng: &mut Rng, src: &[u8]) -> Vec<u8> {
    let mut b = src.to_vec();
    match rng.next() % 10 {
        0 => b.truncate((rng.next() as usize) % b.len()),
        1 => b.extend((0..1 + rng.next() % 8).map(|_| rng.next() as u8)),
        _ => {
            for _ in 0..1 + rng.next() % 3 {
                let i = (rng.next() as usize) % b.len();
                b[i] ^= 1 << (rng.next() % 8);
            }
        }
    }
    b
}
