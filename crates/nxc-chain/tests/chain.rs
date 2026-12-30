//! Проверки этапа 2 на настоящей цепи: созревание награды, реорганизации, двойная трата,
//! невалидные блоки, переполненный блок, одинаковый `state_root` на всех платформах.

use nxc_chain::{Accepted, Block, BlockError, Chain, Transfer, TxError};
use nxc_consensus::algo::Algo;
use nxc_consensus::fee::required_fee;
use nxc_consensus::params::REGTEST;
use nxc_crypto::{Keypair, PublicKey};

const T0: u64 = 1_700_000_000;

fn key(i: u8) -> Keypair {
    Keypair::from_secret(&[i; 32])
}

/// Найти следующий блок: шаблон на вершине, метка = родитель + 120 с.
fn next_block(c: &mut Chain, miner: PublicKey) -> Block {
    let ts = c.tip_header().timestamp + 120;
    let turn = c.regular() + 1;
    c.template(miner, ts, Algo::assigned(turn))
}

fn mine(c: &mut Chain, miner: PublicKey, n: u64) -> Vec<Block> {
    (0..n)
        .map(|_| {
            let b = next_block(c, miner);
            assert_eq!(c.submit(b.clone(), b.header.timestamp), Ok(Accepted::Extended));
            b
        })
        .collect()
}

fn feed(c: &mut Chain, blocks: &[Block]) -> Vec<Result<Accepted, BlockError>> {
    blocks.iter().map(|b| c.submit(b.clone(), b.header.timestamp)).collect()
}

fn pay(c: &Chain, from: &Keypair, to: PublicKey, amount: u64) -> Transfer {
    let nonce = c.state.account(&from.public()).nonce;
    let fee = required_fee(&c.p, amount, nxc_chain::tx::TRANSFER_BASE_BYTES, c.state.globals.circulating);
    Transfer::signed(from, c.p.chain_id, nonce, fee, to, amount, vec![])
}

fn new_chain() -> Chain {
    Chain::new(REGTEST.clone(), T0)
}

#[test]
fn reward_matures_after_100_blocks() {
    let mut c = new_chain();
    let m = key(1);
    mine(&mut c, m.public(), 1);
    let first_reward = c.state.maturing_for(&m.public());
    assert!(first_reward > 0);
    assert_eq!(c.state.account(&m.public()).balance, 0, "сразу тратить нельзя");
    mine(&mut c, key(9).public(), 98); // высота 99
    assert_eq!(c.state.account(&m.public()).balance, 0, "на 99-м блоке ещё рано");
    let t = Transfer::signed(&m, c.p.chain_id, 0, c.p.min_fee, [5; 32], 1, vec![]);
    assert_eq!(c.add_tx(t), Err(TxError::InsufficientFunds));
    mine(&mut c, key(9).public(), 1); // высота 100 — награду блока 1 можно тратить в блоке 101
    assert_eq!(c.state.account(&m.public()).balance, first_reward);
    // Фонд тоже получает только созревшее.
    assert!(c.state.account(&c.p.fund_address).balance > 0);
}

#[test]
fn transfer_flow_and_fees() {
    let mut c = new_chain();
    let (a, b) = (key(1), key(2));
    mine(&mut c, a.public(), 101);
    let before = c.state.account(&a.public()).balance;
    let t = pay(&c, &a, b.public(), 10 * nxc_consensus::COIN);
    let fee = t.fee;
    c.add_tx(t).unwrap();
    let blk = mine(&mut c, key(9).public(), 1);
    assert_eq!(blk[0].txs.len(), 2, "coinbase + перевод");
    assert_eq!(c.state.account(&b.public()).balance, 10 * nxc_consensus::COIN);
    // Созрела награда блока 2 (+), ушло 10 NXC и комиссия (−).
    let matured = c.state.account(&a.public()).balance + 10 * nxc_consensus::COIN + fee - before;
    assert!(matured > 0);
    assert!(c.state.globals.burned_total > 0, "10% комиссии сожжено");
    assert!(c.mempool.is_empty());
}

#[test]
fn bad_transactions_rejected() {
    let mut c = new_chain();
    let a = key(1);
    mine(&mut c, a.public(), 101);
    let good = pay(&c, &a, [2; 32], 1_000);
    let mut bad_sig = good.clone();
    bad_sig.amount += 1;
    assert_eq!(c.add_tx(bad_sig), Err(TxError::BadSignature));
    let low = Transfer::signed(&a, c.p.chain_id, 0, c.p.min_fee - 1, [2; 32], 1_000, vec![]);
    assert!(matches!(c.add_tx(low), Err(TxError::FeeTooLow { .. })));
    let other_net = Transfer::signed(&a, c.p.chain_id + 1, 0, c.p.min_fee, [2; 32], 1_000, vec![]);
    assert_eq!(c.add_tx(other_net), Err(TxError::WrongChain));
    let far = Transfer::signed(&a, c.p.chain_id, 1_000, c.p.min_fee, [2; 32], 1_000, vec![]);
    assert_eq!(c.add_tx(far), Err(TxError::NonceTooFar));
    c.add_tx(good.clone()).unwrap();
    mine(&mut c, key(9).public(), 1);
    assert_eq!(c.add_tx(good), Err(TxError::StaleNonce), "повтор той же транзакции");
}

#[test]
fn tampered_blocks_rejected() {
    let mut c = new_chain();
    mine(&mut c, key(1).public(), 3);
    let good = next_block(&mut c, key(1).public());
    let now = good.header.timestamp;

    let mut b = good.clone();
    b.header.state_root[0] ^= 1;
    assert_eq!(c.submit(b, now), Err(BlockError::BadStateRoot));

    let mut b = good.clone();
    if let nxc_chain::Tx::Coinbase { amount, .. } = &mut b.txs[0] {
        *amount += 1;
    }
    b.header.tx_root = nxc_chain::block::tx_root(&b.txs);
    assert_eq!(c.submit(b, now), Err(BlockError::BadCoinbase), "майнер взял себе больше");

    let mut b = good.clone();
    b.header.target_rx[31] ^= 1;
    assert_eq!(c.submit(b, now), Err(BlockError::BadTarget));

    let mut b = good.clone();
    b.header.timestamp = c.tip_header().timestamp;
    assert!(matches!(c.submit(b, now), Err(BlockError::Timestamp(_))));

    let mut b = good.clone();
    b.header.algo = 1 - b.header.algo;
    assert!(matches!(c.submit(b, now), Err(BlockError::Algo(_))), "чужой алгоритм до запасного выхода");

    let mut b = good.clone();
    b.txs.pop();
    assert_eq!(c.submit(b, now), Err(BlockError::BadTxRoot));

    assert_eq!(c.submit(good, now), Ok(Accepted::Extended), "настоящий блок проходит");
}

/// Две цепи с общим началом; вторая строит ветку длиннее на один блок.
fn reorg_case(depth: u64) -> (Chain, Result<Accepted, BlockError>) {
    let (mut a, mut b) = (new_chain(), new_chain());
    let prefix = mine(&mut a, key(1).public(), 5);
    feed(&mut b, &prefix);
    mine(&mut a, key(1).public(), depth);
    let branch = mine(&mut b, key(2).public(), depth + 1);
    let results = feed(&mut a, &branch);
    for r in &results[..depth as usize] {
        assert_eq!(*r, Ok(Accepted::SideBranch), "пока ветка не тяжелее — не переключаемся");
    }
    (a, results.last().cloned().expect("ветка не пустая"))
}

#[test]
fn reorg_depths_1_10_100_and_101() {
    for depth in [1, 10, 100] {
        let (a, last) = reorg_case(depth);
        assert_eq!(last, Ok(Accepted::Reorg { depth }), "глубина {depth}");
        assert_eq!(a.height(), 5 + depth + 1);
    }
    let (a, last) = reorg_case(101);
    assert_eq!(last, Ok(Accepted::DeepReorgRefused { depth: 101 }), "глубже 100 — не переключаемся");
    assert_eq!(a.height(), 5 + 101, "остались на своей цепи");
}

#[test]
fn reorg_cancels_double_spend_and_returns_txs() {
    let (mut a, mut b) = (new_chain(), new_chain());
    let (payer, shop, thief, friend) = (key(1), key(2), key(3), key(4));
    let prefix = mine(&mut a, payer.public(), 102);
    feed(&mut b, &prefix);

    // Основная цепь: платёж магазину (nonce 0) и отдельный платёж другу (nonce 1).
    let to_shop = pay(&a, &payer, shop.public(), 5_000_000);
    a.add_tx(to_shop.clone()).unwrap();
    mine(&mut a, key(9).public(), 1);
    let to_friend = pay(&a, &payer, friend.public(), 7_000_000);
    a.add_tx(to_friend.clone()).unwrap();
    mine(&mut a, key(9).public(), 2);
    assert_eq!(a.state.account(&shop.public()).balance, 5_000_000);

    // Тайная ветка: те же деньги (nonce 0) уходят себе, ветка на 1 блок длиннее.
    let back_to_me = pay(&b, &payer, thief.public(), 5_000_000);
    b.add_tx(back_to_me).unwrap();
    let branch = mine(&mut b, key(3).public(), 4);
    let last = feed(&mut a, &branch).pop().unwrap();
    assert_eq!(last, Ok(Accepted::Reorg { depth: 3 }));

    assert_eq!(a.state.account(&shop.public()).balance, 0, "платёж магазину отменён");
    assert_eq!(a.state.account(&thief.public()).balance, 5_000_000);
    assert_eq!(a.state.account(&friend.public()).balance, 0);
    // Платёж другу (nonce 1) снова в мемпуле, платёж магазину (nonce 0) — нет: он уже невозможен.
    assert!(a.mempool.contains(&nxc_chain::Tx::Transfer(to_friend).id()));
    assert!(!a.mempool.contains(&nxc_chain::Tx::Transfer(to_shop).id()));
    mine(&mut a, key(9).public(), 1);
    assert_eq!(a.state.account(&friend.public()).balance, 7_000_000, "вернувшийся платёж прошёл");
}

#[test]
fn reorg_removes_immature_reward() {
    let (mut a, mut b) = (new_chain(), new_chain());
    let prefix = mine(&mut a, key(9).public(), 3);
    feed(&mut b, &prefix);
    mine(&mut a, key(1).public(), 2);
    assert!(a.state.maturing_for(&key(1).public()) > 0);
    let branch = mine(&mut b, key(2).public(), 3);
    feed(&mut a, &branch);
    assert_eq!(a.state.maturing_for(&key(1).public()), 0, "награда отброшенных блоков исчезла");
    assert!(a.state.maturing_for(&key(2).public()) > 0);
}

#[test]
fn invalid_branch_keeps_old_chain() {
    let (mut a, mut b) = (new_chain(), new_chain());
    let prefix = mine(&mut a, key(1).public(), 3);
    feed(&mut b, &prefix);
    mine(&mut a, key(1).public(), 2);
    let root_before = a.state.root();
    let tip_before = a.tip();
    let mut branch = mine(&mut b, key(2).public(), 3);
    // Последний блок ветки испорчен внутри (state_root), но заголовок проверку проходит.
    branch[2].header.state_root[5] ^= 1;
    let results = feed(&mut a, &branch);
    assert_eq!(results[2], Err(BlockError::BadStateRoot));
    assert_eq!(a.tip(), tip_before, "вернулись на свою цепь");
    assert_eq!(a.state.root(), root_before);
}

#[test]
fn full_mempool_makes_block_at_most_1mb() {
    let mut c = new_chain();
    let rich: Vec<Keypair> = (10..50).map(key).collect();
    for k in &rich {
        mine(&mut c, k.public(), 1);
    }
    mine(&mut c, key(9).public(), 100);
    // 40 отправителей × 64 транзакции по 419 байт (memo 256) ≈ 1.07 МБ — больше блока.
    for k in &rich {
        let base = c.state.account(&k.public()).nonce;
        for n in 0..64 {
            let t = Transfer::signed(k, c.p.chain_id, base + n, 3 * c.p.min_fee, [7; 32], 1, vec![0; 256]);
            c.add_tx(t).unwrap();
        }
    }
    let b = next_block(&mut c, key(9).public());
    assert!(b.size() <= c.p.max_block_bytes);
    assert!(b.size() > c.p.max_block_bytes - 500, "блок заполнен почти до конца: {}", b.size());
    assert_eq!(c.submit(b.clone(), b.header.timestamp), Ok(Accepted::Extended));
    assert!(!c.mempool.is_empty(), "не влезшее ждёт следующего блока");
}

#[test]
fn memo_costs_more_and_wallet_hint_gets_in_first() {
    let mut c = new_chain();
    let a = key(1);
    mine(&mut c, a.public(), 101);
    // memo 256 байт — 415 байт, три единицы минимальной комиссии.
    let cheap = Transfer::signed(&a, c.p.chain_id, 0, c.p.min_fee, [2; 32], 1, vec![0; 256]);
    assert_eq!(c.add_tx(cheap), Err(TxError::FeeTooLow { required: 3 * c.p.min_fee }));
    assert_eq!(c.suggested_fee(1, 256), 3 * c.p.min_fee, "очередь пустая — обязательная");
}

#[test]
fn pruned_node_keeps_only_recent_blocks_in_memory() {
    let mut p = REGTEST.clone();
    p.history_keep_blocks = 500;
    let (mut a, mut b) = (Chain::new(p.clone(), T0), Chain::new(p, T0));
    b.archive = true;
    let blocks = mine(&mut a, key(1).public(), 800);
    feed(&mut b, &blocks);
    assert_eq!(a.keep_blocks(), 500);
    assert!(!a.has_body(&blocks[0].hash()), "старый блок удалён из памяти");
    assert!(a.block_at(1).is_none());
    assert_eq!(a.main_id(1), Some(blocks[0].hash()), "хеш основной цепи остаётся");
    assert!(a.has_body(&blocks[799].hash()));
    assert!(a.has_body(&blocks[800 - 500].hash()), "последние 500 хранятся");
    assert!(!a.has_body(&blocks[800 - 501].hash()));
    assert!(b.has_body(&blocks[0].hash()), "архив хранит всё");
    assert!(a.stored_bytes() < b.stored_bytes());
    assert_eq!(a.state.root(), b.state.root(), "состояние одинаковое");
    // Реорганизация на 10 блоков на обрезанном узле работает.
    let mut c = Chain::new(a.p.clone(), T0);
    feed(&mut c, &blocks[..790]);
    let branch = mine(&mut c, key(2).public(), 11);
    assert_eq!(feed(&mut a, &branch).pop().unwrap(), Ok(Accepted::Reorg { depth: 10 }));
}

/// Узел поднимается со снимка состояния и последних блоков (J-052) и дальше живёт как раньше:
/// то же состояние, принимает новые блоки, может откатить ветку на `max_reorg_depth`.
#[test]
fn chain_restores_from_snapshot_and_recent_blocks() {
    let mut p = REGTEST.clone();
    p.history_keep_blocks = 500;
    let mut a = Chain::new(p.clone(), T0);
    let (k1, k2) = (key(1), key(2));
    mine(&mut a, k1.public(), 150);
    for i in 0..5u64 {
        a.add_tx(pay(&a, &k1, k2.public(), 1_000 + i)).unwrap();
        mine(&mut a, key(3).public(), 1);
    }
    mine(&mut a, k1.public(), 645);
    let (sh, bytes) = a.snapshot();
    assert_eq!(sh, a.height() - a.p.max_reorg_depth - 1, "снимок на глубине всех отмен");
    let ids: Vec<_> = (0..=a.height()).map(|h| a.main_id(h).unwrap()).collect();
    let votes: Vec<_> = (0..=a.height()).map(|h| a.vote_at(h).unwrap()).collect();
    let recent: Vec<_> = (0..=a.height()).filter_map(|h| a.record(h)).map(|(b, d, w)| (b.clone(), d, w)).collect();
    assert!(recent.len() < ids.len(), "старые блоки не нужны");
    let state = nxc_state::State::decode(&bytes).unwrap();
    let mut r = Chain::restore(p.clone(), T0, &ids, &votes, recent.clone(), sh, state.clone()).unwrap();
    assert_eq!(r.tip(), a.tip());
    assert_eq!(r.state.root(), a.state.root());
    assert_eq!(r.work(&r.tip()), a.work(&a.tip()));
    assert!((0..=a.height()).all(|h| r.vote_at(h) == a.vote_at(h)));
    assert!(Chain::restore(p.clone(), T0, &ids, &votes[..sh as usize], recent.clone(), sh, state.clone()).is_err(), "без голосов старых блоков нельзя");
    // Дальше — одинаково: новый блок от одного принимает другой.
    let next = mine(&mut a, k1.public(), 1);
    assert_eq!(feed(&mut r, &next).pop().unwrap(), Ok(Accepted::Extended));
    // Испорченный снимок не принимается.
    let mut bad = state;
    bad.set_account(k2.public(), nxc_state::Account { balance: 1, nonce: 0 });
    assert!(Chain::restore(p, T0, &ids, &votes, recent, sh, bad).is_err());
}

/// Один и тот же сценарий обязан давать один и тот же `state_root` на любой платформе
/// (x86, ARM, Windows, Linux, Android, 32 и 64 бита). Значение записано при первом прогоне.
#[test]
fn golden_state_root() {
    let mut c = new_chain();
    let (a, b) = (key(1), key(2));
    mine(&mut c, a.public(), 101);
    for i in 0..20u64 {
        let t = pay(&c, &a, b.public(), 1_000_000 + i * 12_345);
        c.add_tx(t).unwrap();
        mine(&mut c, key(3).public(), 1);
    }
    let root: String = c.state.root().iter().map(|x| format!("{x:02x}")).collect();
    assert_eq!(root, GOLDEN, "state_root отличается от записанного — правила или платформа дают другой результат");
}

const GOLDEN: &str = "18f13c2ef91a4df13a944830ce2080eca9c1d309029af284921f0469c6457a2e";

#[test]
fn compact_block_rebuilds_from_mempool() {
    use nxc_chain::compact::CompactBlock;
    let (mut a, mut b) = (new_chain(), new_chain());
    let prefix = mine(&mut a, key(1).public(), 101);
    feed(&mut b, &prefix);
    let payer = key(1);
    let txs: Vec<Transfer> = (0..50).map(|i| {
        Transfer::signed(&payer, a.p.chain_id, i, a.p.min_fee * 10, [2; 32], 1_000, vec![])
    }).collect();
    for t in &txs {
        a.add_tx(t.clone()).unwrap();
    }
    for t in &txs[..45] {
        b.add_tx(t.clone()).unwrap(); // 5 транзакций до b не дошли
    }
    let block = next_block(&mut a, key(9).public());
    let compact = CompactBlock::from_block(&block);
    assert!(compact.size() * 10 < block.size(), "компактный блок в разы меньше");
    let missing = compact.reconstruct(&b.mempool).expect_err("5 транзакций нет");
    assert_eq!(missing.len(), 5);
    let extra: Vec<nxc_chain::Tx> = missing.iter().map(|&i| nxc_chain::Tx::Transfer(txs[i].clone())).collect();
    let rebuilt = compact.fill(&b.mempool, &extra).expect("все транзакции есть");
    assert_eq!(rebuilt, block);
    assert_eq!(b.submit(rebuilt, block.header.timestamp), Ok(Accepted::Extended));
}

// ---------------------------------------------------------------- реестр узлов (J-044)

/// Короткие эпохи для теста: эпоха 20 блоков, ответ в блоках 1–9, залог = 1 награда.
fn node_chain() -> Chain {
    let mut p = REGTEST.clone();
    p.node_epoch = 20;
    p.proof_window = 10;
    p.bond_unlock = 30;
    p.history_keep_blocks = 1_000;
    p.max_reorg_depth = 5;
    p.bond_reward_multiple = 1;
    Chain::new(p, T0)
}

fn node_tx(c: &Chain, k: &Keypair, op: nxc_chain::NodeOp) -> nxc_chain::NodeTx {
    let nonce = c.state.account(&k.public()).nonce;
    nxc_chain::NodeTx::signed(k, c.p.chain_id, nonce, c.p.min_fee * 20, op)
}

/// Ответ на проверку хранения для `node` в текущей эпохе (как его соберёт узел).
fn proof(c: &Chain, node: &Keypair) -> nxc_chain::NodeTx {
    let epoch = (c.height() + 1) / c.p.node_epoch;
    let Some((h, seed)) = c.node_challenge(epoch, &node.public()) else {
        // Момент проверки ещё не наступил — ответ-пустышка (для проверок «рано/не время»).
        return node_tx(c, node, nxc_chain::NodeOp::Proof { epoch, tx_count: 1, tx: vec![], path: vec![] });
    };
    let block = c.block_at(h).unwrap().clone();
    let count = block.txs.len() as u64;
    let i = u64::from_le_bytes(seed[8..16].try_into().unwrap()) % count;
    let path = nxc_chain::block::tx_path(&block.txs, i as usize);
    let tx = block.txs[i as usize].encode();
    node_tx(c, node, nxc_chain::NodeOp::Proof { epoch, tx_count: count as u32, tx, path })
}

/// Домайнить до блока момента проверки узла в этой эпохе (J-118): ответ — в следующих блоках.
fn mine_to_call(c: &mut Chain, node: &Keypair) {
    let epoch = (c.height() + 1) / c.p.node_epoch;
    let call = c.node_call(epoch, &node.public()).expect("первый блок эпохи есть");
    if call > c.height() {
        mine_to(c, call);
    }
}

/// Домайнить до высоты `h` включительно.
fn mine_to(c: &mut Chain, h: u64) {
    let n = h - c.height();
    mine(c, key(9).public(), n);
}

#[test]
fn node_register_prove_get_paid_and_exit() {
    use nxc_chain::{NodeError, NodeOp};
    let mut c = node_chain();
    // Ключ узла — адрес кошелька владельца (J-107).
    let (owner, node, payout, funder) = (key(1), key(1), key(6), key(2));
    // Владелец — не майнер: его баланс меняют только залог и комиссии.
    mine(&mut c, funder.public(), 120);
    c.add_tx(pay(&c, &funder, owner.public(), 500 * nxc_consensus::COIN)).unwrap();
    mine_to(&mut c, 121);
    let bond_expected = {
        let before = c.state.account(&owner.public()).balance;
        let reg = node_tx(&c, &owner, NodeOp::Register { node_key: node.public(), payout: payout.public() });
        let fee = reg.fee;
        c.add_tx(reg).unwrap();
        mine(&mut c, key(9).public(), 1); // высота 122, эпоха 6
        assert!(c.state.node(&node.public()).is_some(), "узел в реестре");
        before - c.state.account(&owner.public()).balance - fee
    };
    assert!(bond_expected >= c.p.min_bond, "залог снят с баланса");
    let foreign = node_tx(&c, &owner, NodeOp::Register { node_key: key(5).public(), payout: payout.public() });
    assert_eq!(c.add_tx(foreign), Err(TxError::Node(NodeError::NotOwnKey)), "чужой адрес как ключ узла не принимается");
    let again = node_tx(&c, &owner, NodeOp::Register { node_key: node.public(), payout: payout.public() });
    assert_eq!(c.add_tx(again), Err(TxError::Node(NodeError::AlreadyRegistered)));
    // Ключу узла — немного монет на комиссии ответов.
    c.add_tx(pay(&c, &owner, node.public(), 10 * nxc_consensus::COIN)).unwrap();
    mine_to(&mut c, 123);
    assert_eq!(c.add_tx(proof(&c, &node)), Err(TxError::Node(NodeError::NotYetEligible)), "в эпохе регистрации не отвечает");

    // Эпоха 7 (блоки 140–159): ответ — в свои `proof_window` блоков от случайного момента (J-118).
    mine_to(&mut c, 140);
    mine_to_call(&mut c, &node);
    let mut bad = proof(&c, &node);
    if let NodeOp::Proof { tx, .. } = &mut bad.op {
        tx[0] ^= 1;
    }
    let bad = nxc_chain::NodeTx::signed(&node, bad.chain_id, bad.nonce, bad.fee, bad.op);
    assert_eq!(c.add_tx(bad), Err(TxError::Node(NodeError::BadProof)), "чужая транзакция не проходит");
    c.add_tx(proof(&c, &node)).unwrap();
    let h = c.height() + 1;
    mine_to(&mut c, h);
    assert!(c.state.is_proved(&node.public()));
    assert_eq!(c.add_tx(proof(&c, &node)), Err(TxError::Node(NodeError::AlreadyProved)));
    let pool = c.state.globals.node_pool;
    mine_to(&mut c, 159); // последний блок эпохи — выплата
    let paid = c.state.account(&payout.public()).balance;
    assert!(paid >= pool, "весь пул эпохи — единственному ответившему: {paid} ≥ {pool}");
    assert_eq!(c.state.globals.node_pool, 0, "делится без остатка на 1 узел");
    assert!(!c.state.is_proved(&node.public()), "отметки сброшены к новой эпохе");

    // Снять узел может только владелец; залог вернётся через bond_unlock блоков.
    let stranger = node_tx(&c, &funder, NodeOp::Exit { node_key: node.public() });
    assert_eq!(c.add_tx(stranger), Err(TxError::Node(NodeError::NotOwner)));
    c.add_tx(node_tx(&c, &owner, NodeOp::Exit { node_key: node.public() })).unwrap();
    mine_to(&mut c, 160);
    assert!(c.state.node(&node.public()).is_none());
    let before = c.state.account(&owner.public()).balance;
    let unlock = 160 + c.p.bond_unlock;
    mine_to(&mut c, unlock);
    assert_eq!(c.state.account(&owner.public()).balance - before, bond_expected, "залог вернулся ровно тем же");
}

#[test]
fn silent_node_is_removed_after_three_epochs_with_bond_back() {
    use nxc_chain::NodeOp;
    let mut c = node_chain();
    let (owner, node) = (key(1), key(1));
    mine(&mut c, owner.public(), 120);
    c.add_tx(node_tx(&c, &owner, NodeOp::Register { node_key: node.public(), payout: owner.public() })).unwrap();
    mine_to(&mut c, 121); // эпоха 6
    let bond = c.state.node(&node.public()).unwrap().bond;
    mine_to(&mut c, 159); // эпоха 7 без ответа
    assert_eq!(c.state.node(&node.public()).unwrap().missed, 1);
    let pool = c.state.globals.node_pool;
    assert!(pool > 0, "никто не ответил — пул копится дальше");
    mine_to(&mut c, 199); // эпохи 8, 9
    assert!(c.state.node(&node.public()).is_none(), "3 эпохи без ответа — узел снят");
    let maturing = c.state.maturing_for(&owner.public());
    assert!(maturing >= bond, "залог созревает обратно владельцу");
}

#[test]
fn node_registry_is_undone_by_reorg() {
    use nxc_chain::NodeOp;
    let (mut a, mut b) = (node_chain(), node_chain());
    let owner = key(1);
    let prefix = mine(&mut a, owner.public(), 120);
    feed(&mut b, &prefix);
    a.add_tx(node_tx(&a, &owner, NodeOp::Register { node_key: owner.public(), payout: owner.public() })).unwrap();
    let with_node = mine(&mut a, key(9).public(), 1);
    assert!(a.state.node(&owner.public()).is_some());
    // Ветка b без регистрации, но длиннее — a переключается, регистрация отменяется.
    let longer = mine(&mut b, key(8).public(), 3);
    for r in feed(&mut a, &longer) {
        assert!(r.is_ok());
    }
    assert!(a.state.node(&owner.public()).is_none(), "регистрация отменена вместе с блоком");
    assert_eq!(a.state.account(&owner.public()), b.state.account(&owner.public()), "залог вернулся на баланс");
    assert_eq!(a.state.root(), b.state.root());
    assert!(a.mempool.len() == 1, "регистрация вернулась в мемпул: {:?}", with_node.len());
}

/// Прежняя testnet: сложность всегда стартовая, даже если блоки идут каждую секунду (J-059).
/// В нынешней testnet и regtest (как в mainnet) LWMA на такие блоки поднимает сложность.
#[test]
fn trial_difficulty_is_fixed_real_rules_adjust() {
    for (p, fixed) in [(nxc_consensus::params::TRIAL.clone(), true), (nxc_consensus::params::TESTNET.clone(), false), (REGTEST.clone(), false)] {
        let start = p.initial_difficulty;
        let mut c = Chain::new(p, T0);
        for _ in 0..40 {
            let h = c.height() + 1;
            let b = c.template(key(1).public(), c.tip_header().timestamp + 1, Algo::assigned(h));
            assert_eq!(c.submit(b.clone(), b.header.timestamp), Ok(Accepted::Extended));
        }
        let d = c.difficulties_after(&c.tip());
        if fixed {
            assert_eq!(d, start, "testnet — стартовая сложность");
        } else {
            assert!(d[0] > start[0] && d[1] > start[1], "LWMA подняла сложность: {d:?}");
        }
    }
}

/// Лёгкий блок перевода (SPEC 3.7, проект; только testnet, J-065): отправитель сам находит
/// блок с маленькой работой BLAKE3; вес 0, награды нет, вся комиссия сжигается.
#[test]
fn light_block_carries_transfer_with_zero_weight() {
    let mut p = nxc_consensus::params::TRIAL.clone();
    p.light_difficulty = 64; // в тесте — мгновенно
    let funds: &'static [([u8; 32], u64)] = Box::leak(vec![(key(1).public(), 100 * nxc_consensus::amount::COIN)].into_boxed_slice());
    p.genesis_funds = funds;
    let mut c = Chain::new(p.clone(), T0);
    let mine_light = |c: &Chain, mut b: Block| {
        while !c.light_pow_ok(&b.header) {
            b.header.nonce += 1;
        }
        b
    };
    // Перевод без доплаты в лёгкий блок не берётся.
    c.add_tx(pay(&c, &key(1), key(2).public(), 5 * nxc_consensus::amount::COIN)).unwrap();
    let ts = T0 + p.light_gap_secs;
    assert!(c.light_template(ts).is_none(), "без доплаты за срочность лёгкого блока нет");
    // С доплатой — берётся (новый перевод с тем же nonce вытесняет старый: комиссия выше).
    let fee = required_fee(&p, 5 * nxc_consensus::amount::COIN, nxc_chain::tx::TRANSFER_BASE_BYTES, c.state.globals.circulating) + p.light_surcharge;
    let t = Transfer::signed(&key(1), p.chain_id, 0, fee, key(2).public(), 5 * nxc_consensus::amount::COIN, vec![]);
    let mut c2 = Chain::new(p.clone(), T0);
    c2.add_tx(t).unwrap();
    let work_before = c2.work(&c2.tip());
    let circ_before = c2.state.globals.circulating;
    // Слишком рано после родителя — отказ.
    let early = c2.light_template(ts - 1).unwrap();
    let early = mine_light(&c2, early);
    assert_eq!(c2.submit(early, ts), Err(BlockError::LightTooSoon));
    // Вовремя — принят, вес не вырос, комиссия сожжена, деньги у получателя.
    let b = c2.light_template(ts).unwrap();
    let b = mine_light(&c2, b);
    assert_eq!(b.header.algo, nxc_chain::LIGHT_ALGO);
    assert_eq!(c2.submit(b.clone(), ts), Ok(Accepted::Extended));
    assert_eq!(c2.work(&c2.tip()), work_before, "лёгкий блок ничего не весит");
    assert_eq!(c2.state.account(&key(2).public()).balance, 5 * nxc_consensus::amount::COIN);
    assert_eq!(c2.state.globals.circulating, circ_before - fee, "вся комиссия сожжена");
    // Второй быстрый перевод того же отправителя в течение 10 минут — доплата +10% (J-066);
    // через 10 минут — снова обычная.
    let base = required_fee(&p, 5 * nxc_consensus::amount::COIN, nxc_chain::tx::TRANSFER_BASE_BYTES, c2.state.globals.circulating);
    assert_eq!(c2.light_fee(&key(1).public(), 5 * nxc_consensus::amount::COIN, ts + 60), base + p.light_surcharge * 110 / 100);
    assert_eq!(c2.light_fee(&key(1).public(), 5 * nxc_consensus::amount::COIN, ts + p.light_window_secs + 1), base + p.light_surcharge);
    assert_eq!(c2.light_fee(&key(2).public(), 5 * nxc_consensus::amount::COIN, ts + 60), base + p.light_surcharge, "другому — без надбавки");
    // Пустой лёгкий блок не принимается.
    assert!(c2.light_template(ts + p.light_gap_secs).is_none());
    let mut empty = b.clone();
    empty.header.prev_hash = c2.tip();
    empty.header.height += 1;
    empty.header.timestamp = ts + p.light_gap_secs;
    empty.txs.clear();
    empty.header.tx_root = nxc_chain::block::tx_root(&[]);
    let empty = mine_light(&c2, empty);
    assert_eq!(c2.submit(empty, ts + p.light_gap_secs), Err(BlockError::LightTxs));
    // Обычный блок майнера ложится сверху и закрепляет перевод.
    let normal = mine(&mut c2, key(3).public(), 1);
    assert!(c2.work(&normal[0].hash()) > work_before);
    // Не больше 5 переводов одного отправителя в лёгком блоке (J-068).
    let mut c3 = Chain::new(p.clone(), T0);
    for nonce in 0..7u64 {
        let fee = required_fee(&p, 1_000, nxc_chain::tx::TRANSFER_BASE_BYTES, c3.state.globals.circulating) + p.light_surcharge * 3;
        c3.add_tx(Transfer::signed(&key(1), p.chain_id, nonce, fee, key(2).public(), 1_000, vec![])).unwrap();
    }
    let tpl = c3.light_template(ts).unwrap();
    assert_eq!(tpl.txs.len() as u64, p.light_max_per_sender, "в заготовке — не больше 5 от одного");
    // Где лёгкие блоки выключены, их нет.
    let mut m = Chain::new(REGTEST.clone(), T0);
    assert!(m.light_template(T0 + 30).is_none());
}

/// Регрессия J-144: лёгкие блоки не видны майнерам и срокам. Две цепи с одними метками обычных блоков,
/// во второй между ними по два лёгких: сложности, очередь алгоритмов и созревание обязаны совпасть.
#[test]
fn light_blocks_do_not_move_difficulty_turns_or_maturity() {
    let mut p = nxc_consensus::params::MAINNET.clone();
    p.light_difficulty = 4;
    p.initial_difficulty = [8_000, 20_000];
    p.coinbase_maturity = 20;
    p.node_epoch = 30;
    p.genesis_funds = Box::leak(vec![(key(1).public(), 100 * nxc_consensus::amount::COIN)].into_boxed_slice());
    let (mut plain, mut busy) = (Chain::new(p.clone(), T0), Chain::new(p.clone(), T0));
    let light = |c: &mut Chain, ts: u64| {
        let from = key(1);
        let (nonce, fee) = (c.state.account(&from.public()).nonce, c.light_fee(&from.public(), 1_000, ts));
        c.add_tx(Transfer::signed(&from, c.p.chain_id, nonce, fee, key(2).public(), 1_000, vec![])).unwrap();
        let mut b = c.light_template(ts).unwrap();
        while !c.light_pow_ok(&b.header) {
            b.header.nonce += 1;
        }
        assert_eq!(c.submit(b, ts), Ok(Accepted::Extended));
    };
    let mut ts = T0;
    for n in 1..=150u64 {
        light(&mut busy, ts + 31);
        light(&mut busy, ts + 62);
        // Неровно: LWMA есть что менять. Каждый 40-й — запасной блок чужого алгоритма.
        let spare = n % 40 == 0;
        ts += if spare { p.fallback_after + 5 } else { 70 + n * 37 % 90 };
        let algo = Algo::assigned(if spare { n + 1 } else { n });
        for c in [&mut plain, &mut busy] {
            let b = c.template(key(3).public(), ts, algo);
            assert_eq!(c.submit(b, ts), Ok(Accepted::Extended), "блок {n}");
        }
        assert_eq!(plain.difficulties_after(&plain.tip()), busy.difficulties_after(&busy.tip()), "сложность после {n}");
        assert_eq!(plain.state.maturing_for(&key(3).public()), busy.state.maturing_for(&key(3).public()), "созревание после {n}");
        assert_eq!((plain.regular(), busy.regular(), busy.height()), (n, n, 3 * n));
    }
    assert_ne!(plain.difficulties_after(&plain.tip()), p.initial_difficulty, "LWMA работала");
    // Перезапуск с диска, когда часть блоков уже удалена из памяти.
    let (sh, bytes) = busy.snapshot();
    let ids: Vec<_> = (0..=busy.height()).map(|h| busy.main_id(h).unwrap()).collect();
    let votes: Vec<_> = (0..=busy.height()).map(|h| busy.vote_at(h).unwrap()).collect();
    let recent: Vec<_> = (20..=busy.height()).filter_map(|h| busy.record(h)).map(|(b, d, w)| (b.clone(), d, w)).collect();
    let mut r = Chain::restore(p, T0, &ids, &votes, recent, sh, nxc_state::State::decode(&bytes).unwrap()).unwrap();
    assert_eq!((r.regular(), r.regular_time(), r.height_of(151)), (150, busy.regular_time(), 451));
    // Смена ветки: два обычных блока поверх предпоследнего вытесняют обычный с лёгкими.
    let mut other = Chain::new(busy.p.clone(), T0);
    let all: Vec<Block> = (1..=busy.height()).map(|h| busy.block_at(h).unwrap().clone()).collect();
    for b in &all[..all.len() - 3] {
        assert_eq!(other.submit(b.clone(), b.header.timestamp), Ok(Accepted::Extended));
    }
    for b in mine(&mut other, key(4).public(), 2) {
        r.submit(b, ts + 1_000).unwrap();
    }
    assert_eq!((r.tip(), r.regular(), r.height()), (other.tip(), 151, 449));
    assert_eq!(r.state.root(), other.state.root());
    assert_eq!(r.difficulties_after(&r.tip()), other.difficulties_after(&other.tip()));
}

/// REGTEST с лёгкими блоками и монетами у `key(1)`.
fn light_params() -> nxc_consensus::params::Params {
    let t = nxc_consensus::params::TRIAL;
    let mut p = REGTEST.clone();
    p.light_blocks = true;
    p.light_difficulty = 4;
    p.light_gap_secs = t.light_gap_secs;
    p.light_max_txs = t.light_max_txs;
    p.light_surcharge = t.light_surcharge;
    p.light_escalation_percent = t.light_escalation_percent;
    p.light_window_secs = t.light_window_secs;
    p.light_max_per_sender = t.light_max_per_sender;
    p.genesis_funds = Box::leak(vec![(key(1).public(), 1_000 * nxc_consensus::amount::COIN)].into_boxed_slice());
    p
}

/// `n` обычных блоков, перед каждым — два лёгких. Возвращает все блоки по порядку.
fn mine_busy(c: &mut Chain, miner: PublicKey, n: u64) -> Vec<Block> {
    let from = key(1);
    let mut out = Vec::new();
    for _ in 0..n {
        for _ in 0..2 {
            let ts = c.tip_header().timestamp + c.p.light_gap_secs;
            let (nonce, fee) = (c.state.account(&from.public()).nonce, c.light_fee(&from.public(), 1_000, ts));
            c.add_tx(Transfer::signed(&from, c.p.chain_id, nonce, fee, key(2).public(), 1_000, vec![])).unwrap();
            let mut b = c.light_template(ts).unwrap();
            while !c.light_pow_ok(&b.header) {
                b.header.nonce += 1;
            }
            assert_eq!(c.submit(b.clone(), ts), Ok(Accepted::Extended));
            out.push(b);
        }
        out.extend(mine(c, miner, 1));
    }
    out
}

/// Регрессия J-151: лёгкие блоки не съедают запас в 100 блоков. Сеть разорвалась: у нас `depth` обычных
/// и вдвое больше лёгких, у соседей на один обычный больше.
#[test]
fn light_blocks_do_not_eat_reorg_limit() {
    for (depth, joins) in [(40u64, true), (100, true), (101, false)] {
        let p = light_params();
        let (mut a, mut b) = (Chain::new(p.clone(), T0), Chain::new(p.clone(), T0));
        let prefix = mine_busy(&mut a, key(3).public(), 5);
        feed(&mut b, &prefix);
        mine_busy(&mut a, key(3).public(), depth);
        assert_eq!(a.height(), 15 + 3 * depth);
        let branch = mine_busy(&mut b, key(4).public(), depth + 1);
        let last = feed(&mut a, &branch).pop().unwrap();
        if joins {
            assert_eq!(last, Ok(Accepted::Reorg { depth }));
            assert_eq!((a.tip(), a.state.root()), (b.tip(), b.state.root()), "сеть снова одна");
            // Снимок для диска после смены ветки — на глубине предела, и цепь с него поднимается.
            let (sh, bytes) = a.snapshot();
            let ids: Vec<_> = (0..=a.height()).map(|h| a.main_id(h).unwrap()).collect();
            let votes: Vec<_> = (0..=a.height()).map(|h| a.vote_at(h).unwrap()).collect();
            let recent: Vec<_> = (0..=a.height()).filter_map(|h| a.record(h)).map(|(b, d, w)| (b.clone(), d, w)).collect();
            let mut r = Chain::restore(p, T0, &ids, &votes, recent, sh, nxc_state::State::decode(&bytes).unwrap()).unwrap();
            assert_eq!((r.tip(), r.state.root(), r.snapshot_height()), (a.tip(), a.state.root(), sh));
        } else {
            assert_eq!(last, Ok(Accepted::DeepReorgRefused { depth }));
            assert_eq!(a.regular(), 5 + depth, "остались на своей цепи");
        }
    }
}

/// Регрессия J-151: в длинной чужой ветке последний блок испорчен — узел возвращается на свою, а не падает.
#[test]
fn long_bad_branch_is_rolled_back() {
    let mut p = light_params();
    p.fixed_difficulty = true; // вес блоков одинаковый: победит ветка, где обычных больше
    let (mut a, mut b) = (Chain::new(p.clone(), T0), Chain::new(p, T0));
    mine(&mut a, key(3).public(), 60);
    let (tip, root) = (a.tip(), a.state.root());
    let mut branch = mine_busy(&mut b, key(4).public(), 61); // 183 блока
    branch.last_mut().unwrap().header.state_root[0] ^= 1;
    assert!(feed(&mut a, &branch).pop().unwrap().is_err());
    assert_eq!((a.tip(), a.state.root(), a.regular()), (tip, root, 60));
    mine(&mut a, key(3).public(), 1);
}

/// Регрессия J-151: начало старой боковой ветки не удаляется отдельно от её живого конца — иначе
/// сложность считалась по обрывку, и правильный блок соседа объявлялся невалидным.
#[test]
fn old_side_branch_has_no_holes() {
    let mut p = REGTEST.clone();
    p.history_keep_blocks = 500;
    let (mut a, mut b) = (Chain::new(p.clone(), T0), Chain::new(p, T0));
    let prefix = mine(&mut a, key(1).public(), 850);
    feed(&mut b, &prefix);
    let branch = mine(&mut b, key(2).public(), 152);
    mine(&mut a, key(1).public(), 101);
    feed(&mut a, &branch[..100]); // высоты 851–950
    mine(&mut a, key(1).public(), 49); // на 1000 — уборка
    let last = feed(&mut a, &branch[100..]).into_iter().find(|r| *r != Ok(Accepted::SideBranch));
    assert_eq!(last, Some(Ok(Accepted::DeepReorgRefused { depth: 150 })));
    // Отжившая целиком ветка уходит из памяти.
    mine(&mut a, key(1).public(), 1_000);
    assert!(!a.has_body(&branch[0].hash()) && !a.has_body(&branch[151].hash()));
}

/// У потолка 50.1 млн новых монет нет — майнеру 0.4 NXC платит фонд; монет не прибавляется (J-075).
#[test]
fn at_ceiling_miner_is_paid_from_fund() {
    use nxc_consensus::emission::ceiling;
    let mut c = new_chain();
    let p = c.p.clone();
    let mut g = c.state.globals;
    g.circulating = ceiling(&p);
    g.epoch_reward = p.tail_reward;
    c.state.set_globals(g);
    c.state.set_account(p.fund_address, nxc_state::Account { balance: 10 * nxc_consensus::amount::COIN, nonce: 0 });
    let blocks = mine(&mut c, key(1).public(), 1);
    let Some(nxc_chain::Tx::Coinbase { amount, .. }) = blocks[0].txs.first() else { panic!("нет coinbase") };
    assert_eq!(*amount, p.ceiling_fund_reward, "майнеру — 0.4 из фонда");
    assert_eq!(c.state.account(&p.fund_address).balance, 10 * nxc_consensus::amount::COIN - p.ceiling_fund_reward);
    assert_eq!(c.state.globals.circulating, ceiling(&p), "монет не прибавилось");
}

// ---------------------------------------------------------------- рынок сделок (J-083)

fn market_tx(c: &Chain, k: &Keypair, op: nxc_chain::NodeOp) -> nxc_chain::NodeTx {
    let nonce = c.next_nonce(&k.public());
    nxc_chain::NodeTx::signed(k, c.p.chain_id, nonce, c.p.min_fee * 200, op)
}

#[test]
fn market_offer_deal_cancel_limit_and_timeout() {
    use nxc_chain::{NodeError, NodeOp};
    use nxc_consensus::COIN;
    let mut p = REGTEST.clone();
    p.market_offer_blocks = 10;
    p.market_deal_blocks = 20;
    let mut c = Chain::new(p, T0);
    let (seller, buyer, rich) = (key(1), key(2), key(3));
    mine(&mut c, rich.public(), 120);
    c.add_tx(pay(&c, &rich, seller.public(), 100 * COIN)).unwrap();
    mine_to(&mut c, 121);
    c.add_tx(pay(&c, &rich, buyer.public(), 100 * COIN)).unwrap();
    mine_to(&mut c, 122);
    let bond = c.p.market_bond;
    let bal = |c: &Chain, k: &Keypair| c.state.account(&k.public()).balance;

    // Открыть: заморожены 30 NXC и залог.
    let open = market_tx(&c, &seller, NodeOp::OfferOpen { kind: 0, amount: 30 * COIN, text: "продаю 30 NXC за 10 $".as_bytes().to_vec() });
    let (id, fee) = (open.offer_id(), open.fee);
    let before = bal(&c, &seller);
    c.add_tx(open).unwrap();
    mine_to(&mut c, 123);
    assert_eq!(before - bal(&c, &seller), 30 * COIN + bond + fee);
    let long = market_tx(&c, &seller, NodeOp::OfferOpen { kind: 0, amount: 1, text: vec![b'x'; 501] });
    assert_eq!(c.add_tx(long), Err(TxError::Node(NodeError::BadOffer)), "текст больше 500 байт");
    assert_eq!(c.add_tx(market_tx(&c, &seller, NodeOp::OfferTake { offer: id })), Err(TxError::Node(NodeError::OwnOffer)));
    assert_eq!(c.add_tx(market_tx(&c, &buyer, NodeOp::DealDone { offer: id, pay: 1 })), Err(TxError::Node(NodeError::OfferNotTaken)));

    // Принять: залога у принявшего нет (J-088) — только комиссия.
    let b0 = bal(&c, &buyer);
    c.add_tx(market_tx(&c, &buyer, NodeOp::OfferTake { offer: id })).unwrap();
    mine_to(&mut c, 124);
    assert_eq!(c.add_tx(market_tx(&c, &seller, NodeOp::OfferCancel { offer: id })), Err(TxError::Node(NodeError::OfferTaken)));
    assert_eq!(c.add_tx(market_tx(&c, &rich, NodeOp::DealDone { offer: id, pay: 1 })), Err(TxError::Node(NodeError::NotParticipant)));
    assert_eq!(c.add_tx(market_tx(&c, &seller, NodeOp::DealDone { offer: id, pay: 31 * COIN })), Err(TxError::Node(NodeError::PayTooBig)));
    // Голоса разошлись — сделка ждёт; совпали — монеты ушли.
    c.add_tx(market_tx(&c, &seller, NodeOp::DealDone { offer: id, pay: 20 * COIN })).unwrap();
    c.add_tx(market_tx(&c, &buyer, NodeOp::DealDone { offer: id, pay: 30 * COIN })).unwrap();
    mine_to(&mut c, 125);
    assert!(c.state.offer(&id).is_some(), "голоса разные — сделка не закрыта");
    c.add_tx(market_tx(&c, &buyer, NodeOp::DealDone { offer: id, pay: 20 * COIN })).unwrap();
    mine_to(&mut c, 126);
    assert!(c.state.offer(&id).is_none(), "оба согласны — сделка закрыта");
    let fees = 3 * c.p.min_fee * 200;
    assert_eq!(bal(&c, &buyer), b0 + 20 * COIN, "покупателю 20 NXC; его комиссии (принять, 2 голоса) заплатил залог (J-090)");
    assert_eq!(bal(&c, &seller), before - fee - 20 * COIN - c.p.min_fee * 200 - fees, "продавцу остаток 10 и залог за вычетом комиссий покупателя");

    // Лимит 2 предложения; непринятое снимается и истекает с возвратом.
    let a = market_tx(&c, &seller, NodeOp::OfferOpen { kind: 1, amount: COIN, text: vec![] });
    let a_id = a.offer_id();
    c.add_tx(a).unwrap();
    mine_to(&mut c, 127);
    c.add_tx(market_tx(&c, &seller, NodeOp::OfferOpen { kind: 1, amount: COIN, text: vec![] })).unwrap();
    mine_to(&mut c, 128);
    assert_eq!(c.add_tx(market_tx(&c, &seller, NodeOp::OfferOpen { kind: 1, amount: COIN, text: vec![] })), Err(TxError::Node(NodeError::TooManyOffers)));
    let s0 = bal(&c, &seller);
    c.add_tx(market_tx(&c, &seller, NodeOp::OfferCancel { offer: a_id })).unwrap();
    mine_to(&mut c, 129);
    assert_eq!(bal(&c, &seller), s0 + COIN + bond - c.p.min_fee * 200, "снятое — монеты и залог обратно");
    let s1 = bal(&c, &seller);
    mine_to(&mut c, 128 + 10);
    assert_eq!(bal(&c, &seller), s1 + COIN + bond, "непринятое через 2 суток (здесь 10 блоков) — всё обратно");

    // Сделка без согласия к сроку: монеты владельцу, его залог (за вычетом комиссии принятия) сгорает.
    let d = market_tx(&c, &seller, NodeOp::OfferOpen { kind: 0, amount: 5 * COIN, text: vec![] });
    let d_id = d.offer_id();
    c.add_tx(d).unwrap();
    mine_to(&mut c, 139);
    c.add_tx(market_tx(&c, &buyer, NodeOp::OfferTake { offer: d_id })).unwrap();
    mine_to(&mut c, 140);
    let (s2, burned) = (bal(&c, &seller), c.state.globals.burned_total);
    mine_to(&mut c, 160);
    assert!(c.state.offer(&d_id).is_none());
    assert_eq!(bal(&c, &seller), s2 + 5 * COIN, "замороженные монеты — владельцу");
    assert!(c.state.globals.burned_total >= burned + bond - c.p.min_fee * 200, "залог автора сгорел");
}

#[test]
fn market_offer_goes_in_light_block_without_miners() {
    use nxc_chain::NodeOp;
    use nxc_consensus::amount::COIN;
    let mut p = nxc_consensus::params::TRIAL.clone();
    p.light_difficulty = 64;
    let funds: &'static [([u8; 32], u64)] = Box::leak(vec![(key(1).public(), 100 * COIN)].into_boxed_slice());
    p.genesis_funds = funds;
    let mut c = Chain::new(p.clone(), T0);
    let op = NodeOp::OfferOpen { kind: 0, amount: 30 * COIN, text: "продаю 30 NXC".as_bytes().to_vec() };
    let size = nxc_chain::NodeTx::signed(&key(1), p.chain_id, 0, 0, op.clone()).size();
    let min = required_fee(&p, 0, size, c.state.globals.circulating);
    // Без доплаты — в лёгкий блок не берётся; с доплатой — берётся.
    c.add_tx(nxc_chain::NodeTx::signed(&key(1), p.chain_id, 0, min, op.clone())).unwrap();
    let ts = T0 + p.light_gap_secs;
    assert!(c.light_template(ts).is_none());
    let t = nxc_chain::NodeTx::signed(&key(1), p.chain_id, 0, min + p.light_surcharge, op);
    let id = t.offer_id();
    let mut c = Chain::new(p.clone(), T0);
    c.add_tx(t).unwrap();
    let mut b = c.light_template(ts).expect("предложение — в лёгком блоке");
    while !c.light_pow_ok(&b.header) {
        b.header.nonce += 1;
    }
    assert_eq!(c.submit(b, ts), Ok(Accepted::Extended));
    let o = c.state.offer(&id).expect("предложение записано без майнера");
    assert_eq!((o.amount, o.bond), (30 * COIN, p.market_bond));
    assert_eq!(c.state.account(&key(1).public()).balance, 100 * COIN - 30 * COIN - p.market_bond - min - p.light_surcharge);
}

#[test]
fn buyer_with_no_coins_takes_and_closes_deal_fee_from_bond() {
    use nxc_chain::NodeOp;
    use nxc_consensus::COIN;
    let mut c = Chain::new(REGTEST.clone(), T0);
    let (seller, buyer, rich) = (key(1), key(2), key(3));
    mine(&mut c, rich.public(), 120);
    c.add_tx(pay(&c, &rich, seller.public(), 100 * COIN)).unwrap();
    mine_to(&mut c, 121);
    let open = market_tx(&c, &seller, NodeOp::OfferOpen { kind: 0, amount: 30 * COIN, text: vec![] });
    let id = open.offer_id();
    c.add_tx(open).unwrap();
    mine_to(&mut c, 122);
    assert_eq!(c.state.account(&buyer.public()).balance, 0, "у покупателя ни одной монеты");
    let take = market_tx(&c, &buyer, NodeOp::OfferTake { offer: id });
    let fee = take.fee;
    c.add_tx(take).unwrap();
    mine_to(&mut c, 123);
    assert_eq!(c.state.offer(&id).unwrap().bond, c.p.market_bond - fee, "комиссию принятия заплатил залог");
    c.add_tx(market_tx(&c, &buyer, NodeOp::DealDone { offer: id, pay: 30 * COIN })).unwrap();
    c.add_tx(market_tx(&c, &seller, NodeOp::DealDone { offer: id, pay: 30 * COIN })).unwrap();
    mine_to(&mut c, 124);
    assert!(c.state.offer(&id).is_none());
    assert_eq!(c.state.account(&buyer.public()).balance, 30 * COIN, "покупатель получил все 30, ничего не потратив");
}

#[test]
fn account_history_newest_first_with_pending_and_paging() {
    use nxc_chain::Tx;
    let mut c = new_chain();
    let (a, b) = (key(1), key(2));
    mine(&mut c, a.public(), 101);
    c.add_tx(pay(&c, &a, b.public(), 3 * nxc_consensus::COIN)).unwrap();
    mine(&mut c, key(9).public(), 1); // перевод a→b на высоте 102
    c.add_tx(pay(&c, &a, b.public(), nxc_consensus::COIN)).unwrap(); // ждёт в мемпуле

    let h = c.history(&a.public(), 0, 5);
    assert_eq!(h.len(), 5);
    assert_eq!(h[0].0, 0, "сначала ждущий в мемпуле");
    assert!(matches!(&h[1].2, Tx::Transfer(t) if t.amount == 3 * nxc_consensus::COIN));
    assert_eq!(h[1].0, 102);
    assert!(matches!(h[2].2, Tx::Coinbase { height: 101, .. }), "дальше награды, от новых к старым");
    // Следующая страница — ниже последней высоты, без мемпула.
    let next = c.history(&a.public(), h[4].0, 200);
    assert_eq!(next.len(), 101 - 3);
    assert!(next.iter().all(|x| x.0 < h[4].0 && x.0 > 0));
    // Получатель видит только приход; чужой счёт — ничего.
    let hb = c.history(&b.public(), 0, 10);
    assert_eq!(hb.len(), 1);
    assert!(c.history(&key(7).public(), 0, 10).is_empty());
}

#[test]
fn claim_moves_height_for_free_only_with_maturing_rewards() {
    let t = nxc_consensus::params::TRIAL;
    let mut p = REGTEST.clone();
    p.light_blocks = true;
    p.light_claim = true; // в сетях выключено (J-098) — проверяем само правило
    p.light_difficulty = 64;
    p.light_gap_secs = t.light_gap_secs;
    p.light_max_txs = t.light_max_txs;
    p.light_surcharge = t.light_surcharge;
    p.light_escalation_percent = t.light_escalation_percent;
    p.light_window_secs = t.light_window_secs;
    p.light_max_per_sender = t.light_max_per_sender;
    let mut c = Chain::new(p.clone(), T0);
    let (miner, nobody) = (key(1), key(2));
    mine(&mut c, miner.public(), 2);
    assert!(c.state.maturing_for(&miner.public()) > 0);
    assert_eq!(c.state.account(&miner.public()).balance, 0, "доступных монет нет");
    // Без созревающих — бесплатно нельзя.
    assert!(c.add_tx(Transfer::signed(&nobody, p.chain_id, 0, 0, nobody.public(), 0, vec![])).is_err());
    let claim = Transfer::signed(&miner, p.chain_id, 0, 0, miner.public(), 0, vec![]);
    c.add_tx(claim).unwrap();
    let ts = c.tip_header().timestamp + p.light_gap_secs;
    let before = c.height();
    let mut b = c.light_template(ts).expect("пустой перевод себе — в лёгком блоке");
    while !c.light_pow_ok(&b.header) {
        b.header.nonce += 1;
    }
    assert_eq!(c.submit(b, ts), Ok(Accepted::Extended));
    assert_eq!(c.height(), before + 1, "высота выросла без майнера и без комиссии");
    assert_eq!(c.state.account(&miner.public()).nonce, 1);
    // Выключено (как в сетях сейчас) — бесплатный перевод себе не принимается.
    let mut off = p.clone();
    off.light_claim = false;
    let mut c = Chain::new(off.clone(), T0);
    mine(&mut c, miner.public(), 2);
    assert!(c.add_tx(Transfer::signed(&miner, off.chain_id, 0, 0, miner.public(), 0, vec![])).is_err());
}

#[test]
fn fund_pays_only_owner_and_tops_up_node_pool() {
    use nxc_chain::NodeOp;
    use nxc_consensus::COIN;
    let (fund, owner, thief) = (key(7), key(8), key(9));
    let mut p = REGTEST.clone();
    p.fund_address = fund.public();
    p.fund_owner = owner.public();
    p.node_epoch = 20;
    p.proof_window = 10;
    p.history_keep_blocks = 1_000;
    p.bond_reward_multiple = 1;
    let mut c = Chain::new(p.clone(), T0);
    mine(&mut c, key(1).public(), 120);
    let fb = c.state.account(&fund.public()).balance;
    assert!(fb > 0, "фонд копится сам, без ключа");
    // Вывод с фонда: на чужой адрес — нет, на личный адрес владельца — да.
    let to_thief = Transfer::signed(&fund, p.chain_id, 0, c.p.min_fee * 30, thief.public(), COIN, vec![]);
    assert_eq!(c.add_tx(to_thief), Err(TxError::Node(nxc_chain::NodeError::FundOnlyToOwner)));
    c.add_tx(Transfer::signed(&fund, p.chain_id, 0, c.p.min_fee * 30, owner.public(), COIN, vec![])).unwrap();
    mine(&mut c, key(1).public(), 1);
    assert_eq!(c.state.account(&owner.public()).balance, COIN);
    // Фонд доплачивает узлам: в эпоху с ответившим узлом 1% фонда уходит в пул и выплачивается.
    let node = key(1);
    c.add_tx(node_tx(&c, &node, NodeOp::Register { node_key: node.public(), payout: node.public() })).unwrap();
    mine_to(&mut c, 140);
    mine_to_call(&mut c, &node);
    c.add_tx(proof(&c, &node)).unwrap();
    mine_to(&mut c, 157);
    let b157 = c.state.account(&fund.public()).balance;
    mine_to(&mut c, 158);
    let before = c.state.account(&fund.public()).balance;
    let inc = before - b157; // обычный приход фонда за блок
    mine_to(&mut c, 159);
    let after = c.state.account(&fund.public()).balance;
    let expected = before - before / 100 + inc;
    assert!(after.abs_diff(expected) < COIN / 10, "фонд отдал 1% в пул узлов: {after} ≈ {expected}");
    assert_eq!(c.state.globals.node_pool, 0, "пул выплачен единственному узлу");
}

/// Фонд основной сети — адреса, присланные пользователем и сверенные с файлами кошельков (J-146).
#[test]
fn mainnet_fund_addresses_are_users() {
    use nxc_crypto::wallet_keys::parse_address;
    let m = &nxc_consensus::params::MAINNET;
    assert_eq!(parse_address("M1QDNCPSRCAKS77CMEKLFX4KZXL27T4MHQGC52D27Y32R5GRY48MTQDHZYPA"), Some(m.fund_address));
    assert_eq!(parse_address("M17J52YKMDVTZ2XNQVCY8N90GVT2ZRGX4NYDSQQWKV4WES8MGPF25QTRDV0W"), Some(m.fund_owner));
    assert_eq!((m.fund_at(1), m.fund_switch_height), (m.fund_address, 0));
}

#[test]
fn fund_address_switches_at_height_and_testnet_address_is_users() {
    use nxc_crypto::wallet_keys::parse_address;
    let t = &nxc_consensus::params::TESTNET;
    assert_eq!(parse_address("M1AT773EC9JYQ9WSH27C4VL9ZQXRDZ48KRAX0YPSNNEGQ4RL9FRJ9SKDVE8V"), Some(t.fund_address), "фонд testnet — адрес пользователя (J-113)");
    assert_eq!(parse_address("M148SPZDDHK30LA9SUUU8JTGZ7GQ2M53VYDKWLPWGNVX7TNECLGTCQRSRX6D"), Some(t.fund_owner), "вывод — на testarturwolet");
    assert_eq!((t.fund_at(1), t.fund_switch_height), (t.fund_address, 0));
    let (old, new) = (key(7), key(8));
    let mut p = REGTEST.clone();
    p.fund_address_old = old.public();
    p.fund_address = new.public();
    p.fund_switch_height = 5;
    let mut c = Chain::new(p.clone(), T0);
    mine(&mut c, key(1).public(), 4 + p.coinbase_maturity);
    let o = c.state.account(&old.public()).balance;
    assert!(o > 0, "блоки 1–4 платили на прежний адрес");
    mine(&mut c, key(1).public(), 5);
    assert_eq!(c.state.account(&old.public()).balance, o, "с блока 5 прежний адрес больше ничего не получает");
    assert!(c.state.account(&new.public()).balance > 0, "новый адрес фонда получает");
}

#[test]
fn free_node_gets_small_share_bonded_gets_rest_check_at_random_moment() {
    use nxc_chain::{NodeError, NodeOp};
    let mut c = node_chain();
    let (bonded, free) = (key(1), key(3));
    mine(&mut c, bonded.public(), 120);
    c.add_tx(pay(&c, &bonded, free.public(), 10 * nxc_consensus::COIN)).unwrap();
    mine_to(&mut c, 121);
    let before_free = c.state.account(&free.public()).balance;
    c.add_tx(node_tx(&c, &bonded, NodeOp::Register { node_key: bonded.public(), payout: bonded.public() })).unwrap();
    c.add_tx(node_tx(&c, &free, NodeOp::RegisterFree { node_key: free.public(), payout: free.public() })).unwrap();
    mine_to(&mut c, 122);
    assert_eq!(c.state.node(&free.public()).unwrap().bond, 0, "бесплатный узел — без залога");
    assert_eq!(before_free - c.state.account(&free.public()).balance, c.p.min_fee * 20, "снята только комиссия");
    // Эпоха 7: у каждого свой момент проверки; до него ответ не принимается.
    mine_to(&mut c, 140);
    let calls = [(&bonded, c.node_call(7, &bonded.public()).unwrap()), (&free, c.node_call(7, &free.public()).unwrap())];
    assert!(calls.iter().all(|(_, h)| (141..150).contains(h)), "момент — внутри эпохи");
    let mut order = calls.to_vec();
    order.sort_by_key(|(_, h)| *h);
    for (k, call) in order {
        if c.height() < call {
            assert_eq!(c.add_tx(proof(&c, k)).unwrap_err(), TxError::Node(NodeError::WrongTime), "до момента проверки ответ не принимается");
            mine_to(&mut c, call);
        }
        c.add_tx(proof(&c, k)).unwrap();
        let h = c.height() + 1;
        mine_to(&mut c, h);
        assert!(c.state.is_proved(&k.public()));
    }
    mine_to(&mut c, 158);
    let pool = c.state.globals.node_pool;
    let (b0, f0) = (c.state.account(&bonded.public()).balance, c.state.account(&free.public()).balance);
    mine_to(&mut c, 159);
    let free_got = c.state.account(&free.public()).balance - f0;
    // Пул в момент выплаты чуть больше: в него входит доля блока 159 и 1% фонда (J-110).
    let pct = free_got * 1000 / pool;
    assert!((100..=105).contains(&pct), "бесплатному — 10% пула: {pct}‰");
    assert!(c.state.account(&bonded.public()).balance - b0 >= pool - free_got, "узлу с залогом — остальные 90% (плюс награды майнера)");
}

/// Основная сеть: до назначенного времени блоков не бывает; после — монет с нуля, награда
/// созревает 100 блоков, перевод проходит, фонд и сжигание считаются, тестовый перевод не годится.
#[test]
fn mainnet_starts_only_at_launch_and_works_after() {
    use nxc_consensus::params::{LAUNCH_NOT_SET, MAINNET, TESTNET};
    // Сейчас дата не назначена: блок с нынешними часами невозможен ни с какой меткой.
    let now = 1_800_000_000;
    let mut closed = Chain::new(nxc_consensus::Params { genesis_time: LAUNCH_NOT_SET, ..MAINNET }, LAUNCH_NOT_SET);
    for ts in [now, LAUNCH_NOT_SET + 120] {
        let b = closed.template(key(1).public(), ts, Algo::assigned(1));
        assert!(matches!(closed.submit(b, now), Err(BlockError::Timestamp(_))), "метка {ts}");
    }
    assert_eq!(closed.height(), 0);

    // Запуск назначен: за 5 минут до него — нельзя, в срок — можно.
    let p = nxc_consensus::Params { genesis_time: now, ..MAINNET };
    let mut c = Chain::new(p.clone(), p.genesis_time);
    assert_eq!(c.state.globals.circulating, 0, "премайна нет");
    let early = c.template(key(1).public(), now + 1, Algo::assigned(1));
    assert!(matches!(c.submit(early, now - 300), Err(BlockError::Timestamp(_))));
    let (a, b) = (key(1), key(2));
    mine(&mut c, a.public(), 101);
    assert!(c.state.account(&p.fund_address).balance > 0);
    let foreign = Transfer::signed(&a, TESTNET.chain_id, 0, nxc_consensus::COIN, b.public(), nxc_consensus::COIN, vec![]);
    assert!(c.add_tx(foreign).is_err(), "перевод тестовой сети в основной не действует");
    let t = pay(&c, &a, b.public(), 10 * nxc_consensus::COIN);
    c.add_tx(t).unwrap();
    mine(&mut c, key(9).public(), 1);
    assert_eq!(c.state.account(&b.public()).balance, 10 * nxc_consensus::COIN);
}

/// Счёт «2 из 3» (SPEC 2.5): пополняется обычным переводом, тратится двумя подписями, повтор и
/// одна подпись не проходят. Фонд на таком счёте по-прежнему платит только владельцу.
#[test]
fn multi_account_pays_with_two_of_three() {
    use nxc_chain::Multi;
    let keys = [key(1), key(2), key(3)];
    let m = Multi::new(2, keys.iter().map(Keypair::public).collect()).unwrap();
    let mut c = new_chain();
    mine(&mut c, key(1).public(), 101);
    let t = pay(&c, &key(1), m.address(), 10 * nxc_consensus::COIN);
    c.add_tx(t).unwrap();
    mine(&mut c, key(9).public(), 1);
    assert_eq!(c.state.account(&m.address()).balance, 10 * nxc_consensus::COIN);

    let circ = c.state.globals.circulating;
    let fee = required_fee(&c.p, nxc_consensus::COIN, m.full_size(), circ);
    let mut t = Transfer::multi(m.clone(), c.p.chain_id, 0, fee, key(5).public(), nxc_consensus::COIN, vec![]);
    t.add_signature(&keys[0]);
    assert!(c.request_open(&t));
    assert!(c.add_tx(t.clone()).is_err(), "одной подписи мало");
    t.add_signature(&keys[2]);
    let mut cheap = Transfer { fee: c.p.min_fee, amount: 1, ..t.clone() };
    cheap.auth = nxc_chain::Auth::Multi(m.clone());
    assert!(keys[..2].iter().all(|k| cheap.add_signature(k)) && cheap.signature_ok());
    assert!(c.add_tx(cheap).is_err(), "платить надо за весь размер");
    c.add_tx(t.clone()).unwrap();
    let b = mine(&mut c, key(9).public(), 1);
    assert_eq!(b[0].txs.len(), 2);
    assert_eq!(c.state.account(&key(5).public()).balance, nxc_consensus::COIN);
    assert_eq!(c.state.account(&m.address()).balance, 9 * nxc_consensus::COIN - fee);
    assert!(c.add_tx(t.clone()).is_err() && !c.request_open(&t), "повтор");
    assert_eq!(c.history(&m.address(), 0, 10).len(), 2, "история счёта");

    let p = nxc_consensus::Params { fund_address: m.address(), fund_owner: key(7).public(), ..REGTEST };
    let mut c = Chain::new(p, T0);
    mine(&mut c, key(1).public(), 101);
    for (to, ok) in [(key(5).public(), false), (key(7).public(), true)] {
        let mut t = Transfer::multi(m.clone(), c.p.chain_id, 0, fee, to, nxc_consensus::COIN, vec![]);
        assert_eq!(c.request_open(&t), ok);
        assert!(keys[..2].iter().all(|k| t.add_signature(k)));
        assert_eq!(c.add_tx(t).is_ok(), ok);
    }
}

/// Сейф с меняющимся составом (SPEC 2.6): создать, впустить людей, платить по правилу, убрать.
#[test]
fn vault_grows_and_rule_follows_members() {
    use nxc_chain::tx::sign_consent;
    use nxc_chain::chain::NodeError;
    use nxc_chain::{NodeOp, NodeTx, VaultAct, VaultAuth};
    const COIN: u64 = nxc_consensus::COIN;
    let k: Vec<Keypair> = (1..=6).map(key).collect();
    let mut c = new_chain();
    mine(&mut c, k[0].public(), 103);
    let create = |c: &Chain, rule, max, name: &[u8]| {
        let op = NodeOp::VaultCreate { rule, max, name: name.to_vec() };
        NodeTx::signed(&k[0], c.p.chain_id, c.next_nonce(&k[0].public()), 10 * c.p.min_fee, op)
    };
    for (rule, max, name) in [((0, 0), 0, &b"x"[..]), ((3, 2), 0, b"x"), ((4, 0), 3, b"x"), ((101, 0), 0, b"x"), ((1, 0), 1001, b"x"), ((1, 0), 0, &[b'x'; 61]), ((1, 0), 0, b"\xff")] {
        assert_eq!(c.add_tx(create(&c, rule, max, name)), Err(TxError::Node(NodeError::BadVault)), "{rule:?} {max}");
    }
    let t = create(&c, (1, 2), 4, "Банка".as_bytes());
    let v = t.vault_address();
    assert!(!nxc_crypto::is_key(&v));
    c.add_tx(t).unwrap();
    mine(&mut c, key(9).public(), 1);
    assert_eq!(c.vault_need(&v), Some(1));
    let t = pay(&c, &k[0], v, 20 * COIN);
    c.add_tx(t).unwrap();
    mine(&mut c, key(9).public(), 1);

    let act = |c: &Chain, act: VaultAct, to: PublicKey, amount: u64, signers: &[usize]| {
        let fee = required_fee(&c.p, amount, VaultAuth::full_size(&act, signers.len() as u64), c.state.globals.circulating);
        let mut t = Transfer::vault(v, act, c.p.chain_id, c.state.account(&v).nonce, fee, to, amount);
        assert!(signers.iter().all(|i| t.add_signature(&k[*i])));
        t
    };
    let join = |c: &Chain, i: usize, signers: &[usize]| act(c, VaultAct::Add(sign_consent(&k[i], c.p.chain_id, &v)), k[i].public(), 0, signers);
    // Посторонний не впустит себя сам, создатель — впускает.
    assert_eq!(c.add_tx(join(&c, 1, &[1])), Err(TxError::Node(NodeError::NotMember)));
    for (i, signers) in [(1, &[0][..]), (2, &[1]), (3, &[0, 2])] {
        let t = join(&c, i, signers);
        assert!(c.request_open(&t));
        c.add_tx(t).unwrap();
        mine(&mut c, key(9).public(), 1);
        assert!(c.state.vault(&v).unwrap().has(&k[i].public()), "{i}");
    }
    assert_eq!(c.vault_need(&v), Some(2), "половина от 4");
    assert_eq!(c.add_tx(join(&c, 4, &[0, 1])), Err(TxError::Node(NodeError::VaultFull)), "предел 4");
    assert_eq!(c.add_tx(join(&c, 3, &[0, 1])), Err(TxError::Node(NodeError::BadMember)), "уже участник");

    // Платят ровно двое.
    let to = key(50).public();
    assert_eq!(c.add_tx(act(&c, VaultAct::Pay, to, COIN, &[0])), Err(TxError::Node(NodeError::WrongSignatures)));
    assert_eq!(c.add_tx(act(&c, VaultAct::Pay, to, COIN, &[0, 1, 2])), Err(TxError::Node(NodeError::WrongSignatures)));
    assert_eq!(c.add_tx(act(&c, VaultAct::Pay, to, COIN, &[0, 5])), Err(TxError::Node(NodeError::NotMember)));
    let t = act(&c, VaultAct::Pay, to, COIN, &[1, 3]);
    c.add_tx(t.clone()).unwrap();
    mine(&mut c, key(9).public(), 1);
    assert_eq!(c.state.account(&to).balance, COIN);
    assert!(c.add_tx(t).is_err(), "повтор");

    // Убрали — подпись больше не действует; последнего убрать нельзя.
    for (out, signers) in [(3, &[0, 1][..]), (2, &[0, 1]), (1, &[0])] {
        c.add_tx(act(&c, VaultAct::Remove, k[out].public(), 0, signers)).unwrap();
        mine(&mut c, key(9).public(), 1);
        assert!(!c.state.vault(&v).unwrap().has(&k[out].public()));
    }
    assert_eq!(c.add_tx(act(&c, VaultAct::Pay, to, COIN, &[1])), Err(TxError::Node(NodeError::NotMember)));
    assert_eq!(c.add_tx(act(&c, VaultAct::Remove, k[0].public(), 0, &[0])), Err(TxError::Node(NodeError::BadMember)));

    // Следующее действие ждёт своего блока: иначе после смены состава оно застряло бы в очереди.
    let first = join(&c, 1, &[0]);
    let mut second = act(&c, VaultAct::Pay, to, COIN, &[]);
    second.nonce += 1;
    second.add_signature(&k[0]);
    c.add_tx(first).unwrap();
    assert_eq!(c.add_tx(second), Err(TxError::NonceTooFar));
}

/// Голоса в настоящей цепи (SPEC 12, J-135): окно 144, порог 108, ожидание 1 окно.
#[test]
fn votes_activate_deployment_in_real_chain() {
    use nxc_consensus::versionbits::DeploymentState::*;
    let mut c = new_chain();
    let w = c.p.vote_window;
    let d = c.p.deployments[0];
    let state = |c: &Chain| c.deployment_state(&d, c.height() + 1);
    // Против — 36 блоков, дальше за: 143 − 36 = 107, на один меньше порога.
    c.vote_no.insert(d.name.into());
    mine(&mut c, key(1).public(), 36);
    c.vote_no.clear();
    mine(&mut c, key(1).public(), w - 1 - 36);
    assert_eq!((c.window_votes(0, d.bit), state(&c)), ((107, w), Started));
    // Второе окно — все за. Решение только на границе окна; откат через границу его отменяет.
    mine(&mut c, key(1).public(), w - 1);
    assert_eq!(state(&c), Started);
    let mut other = new_chain();
    for h in 1..=c.height() {
        feed(&mut other, &[c.block_at(h).unwrap().clone()]);
    }
    mine(&mut c, key(1).public(), 1);
    assert_eq!(state(&c), LockedIn { since_window: 2 });
    assert_eq!(c.update_warning(), None, "своё предложение — не чужое обновление");
    other.vote_no.insert(d.name.into());
    let branch = mine(&mut other, key(2).public(), 2);
    assert_eq!(feed(&mut c, &branch).pop().unwrap(), Ok(Accepted::Reorg { depth: 1 }));
    assert_eq!((c.window_votes(1, d.bit).0, state(&c)), (w - 1, LockedIn { since_window: 2 }));
    assert!((0..=c.height()).all(|h| c.vote_at(h) == other.vote_at(h)));
    assert_eq!(c.block_at(2 * w).unwrap().header.version, 1 << 24, "после решения бит больше не ставят");
    while c.height() + 1 < 3 * w {
        assert_eq!(state(&c), LockedIn { since_window: 2 });
        mine(&mut c, key(1).public(), 1);
    }
    assert_eq!(state(&c), Active);
}

/// Программа без нового предложения замечает, что сеть его принимает (SPEC 12.5).
#[test]
fn outdated_node_is_warned() {
    use nxc_chain::chain::UpdateWarning;
    let mut c = new_chain();
    let w = c.p.vote_window;
    let vote = |c: &mut Chain, n: u64, bit: u32| {
        for _ in 0..n {
            let mut b = next_block(c, key(1).public());
            b.header.version |= bit;
            assert_eq!(feed(c, &[b]), [Ok(Accepted::Extended)]);
        }
    };
    vote(&mut c, w - 1, 0);
    assert_eq!(c.update_warning(), None);
    vote(&mut c, w / 2, 1 << 5);
    vote(&mut c, w / 2, 0);
    assert_eq!(c.update_warning(), None, "ровно половина — ещё нет");
    vote(&mut c, w / 2 + 1, 1 << 5);
    vote(&mut c, w / 2 - 1, 0);
    assert_eq!(c.update_warning(), Some(UpdateWarning::Voting));
    vote(&mut c, w, 1 << 5);
    assert_eq!(c.update_warning(), Some(UpdateWarning::LockedIn { active_at: 5 * w }));
}

/// Замок на монеты (SPEC 2.7): забрать секретом до срока, иначе возврат хозяину.
#[test]
fn lock_claim_refund_and_limits() {
    use nxc_chain::chain::NodeError;
    use nxc_chain::{NodeOp, NodeTx};
    const COIN: u64 = nxc_consensus::COIN;
    let (owner, to, other) = (key(1), key(2), key(3));
    let mut c = new_chain();
    mine(&mut c, owner.public(), 103);
    let secret = [9u8; 32];
    let hash = nxc_crypto::sha256(&secret);
    let total = |c: &Chain| c.state.locks().map(|(_, l)| l.amount).sum::<u64>();
    let make = |c: &Chain, k: &Keypair, op: NodeOp| NodeTx::signed(k, c.p.chain_id, c.next_nonce(&k.public()), 2 * c.p.min_fee, op);
    let create = |c: &Chain, to: PublicKey, amount, until| make(c, &owner, NodeOp::LockCreate { to, amount, hash, until });
    let claim = |c: &Chain, k: &Keypair, lock, secret| make(c, k, NodeOp::LockClaim { lock, owner: owner.public(), secret });
    let now = c.chain_time();
    let vault = nxc_crypto::not_a_key(&[1; 32]);
    for (to, amount, until) in [(owner.public(), COIN, now + 9_000), (to.public(), c.p.lock_min_amount - 1, now + 9_000), (vault, COIN, now + 9_000), (to.public(), COIN, now + c.p.lock_max_secs + 1)] {
        assert_eq!(c.add_tx(create(&c, to, amount, until)), Err(TxError::Node(NodeError::BadLock)));
    }

    // Забирает получатель без единой монеты: комиссию платит замок.
    let t = create(&c, to.public(), 5 * COIN, now + 9_000);
    let id = t.lock_id();
    // Все монеты сети: счета, созревающее, пул узлов и запертое. Должно сходиться всегда.
    let check = |c: &Chain| {
        let who = [owner.public(), to.public(), other.public(), key(9).public(), c.p.fund_at(c.height())];
        let held: u64 = who.iter().map(|k| c.state.account(k).balance + c.state.maturing_for(k)).sum();
        assert_eq!(held + c.state.globals.node_pool + total(c), c.state.globals.circulating);
    };
    check(&c);
    c.add_tx(t).unwrap();
    mine(&mut c, key(9).public(), 1);
    assert_eq!(total(&c), 5 * COIN);
    check(&c);
    assert_eq!(c.add_tx(claim(&c, &to, id, [8; 32])), Err(TxError::Node(NodeError::WrongSecret)));
    assert_eq!(c.add_tx(claim(&c, &other, id, secret)), Err(TxError::Node(NodeError::NotParticipant)), "секрет без ключа получателя бесполезен");
    let t = claim(&c, &to, id, secret);
    c.add_tx(t.clone()).unwrap();
    mine(&mut c, key(9).public(), 1);
    assert_eq!((c.state.account(&to.public()).balance, total(&c)), (5 * COIN - t.fee, 0));
    check(&c);
    assert_eq!(c.add_tx(claim(&c, &to, id, secret)), Err(TxError::Node(NodeError::UnknownLock)), "второй раз нельзя");
    // Секрет виден хозяину замка в истории.
    assert!(c.history(&owner.public(), 0, 5).iter().any(|(_, _, t)| matches!(t, nxc_chain::Tx::Node(n) if matches!(n.op, NodeOp::LockClaim { secret: s, .. } if s == secret))));

    // Срок вышел: ровно на границе забрать уже нельзя, монеты вернулись сами.
    let until = c.chain_time() + 5 * c.p.block_time_secs;
    let t = create(&c, to.public(), 7 * COIN, until);
    let id = t.lock_id();
    c.add_tx(t).unwrap();
    mine(&mut c, key(9).public(), 1);
    while c.chain_time() + c.p.block_time_secs < until {
        mine(&mut c, key(9).public(), 1);
    }
    // Заявка ждала в очереди, но в последний блок до срока не попала — из очереди её убирают.
    let late = claim(&c, &to, id, secret);
    assert!(c.chain_time() < until);
    let mut twin = Chain::new(c.p.clone(), T0);
    for h in 1..=c.height() {
        feed(&mut twin, &[c.block_at(h).unwrap().clone()]);
    }
    c.add_tx(late.clone()).unwrap();
    let without = mine(&mut twin, key(9).public(), 1);
    assert_eq!(feed(&mut c, &without), [Ok(Accepted::Extended)]);
    assert!(c.chain_time() >= until);
    assert_eq!(c.mempool.len(), 0, "просроченная заявка не занимает номер");
    assert_eq!(c.add_tx(late), Err(TxError::Node(NodeError::LockExpired)));
    let was = c.state.account(&owner.public()).balance;
    assert_eq!(total(&c), 7 * COIN);
    let b = mine(&mut c, key(9).public(), 1);
    assert!(total(&c) == 0 && c.state.account(&owner.public()).balance >= was + 7 * COIN, "вернулось само");
    check(&c);
    assert_eq!(feed(&mut twin, &b), [Ok(Accepted::Extended)], "другой узел считает так же");

    // Срок уже прошёл при записи: вернулось в том же блоке, сеть не застряла.
    c.add_tx(create(&c, to.public(), COIN, 1)).unwrap();
    mine(&mut c, key(9).public(), 1);
    assert_eq!((total(&c), c.mempool.len()), (0, 0));
    check(&c);
}

/// Смена ветки возвращает замок и монеты; за блок возвращается не больше предела.
#[test]
fn lock_reorg_and_expiry_cap() {
    use nxc_chain::{NodeOp, NodeTx};
    const COIN: u64 = nxc_consensus::COIN;
    let owner = key(1);
    let mut p = REGTEST.clone();
    p.lock_expire_per_block = 2;
    let mut c = Chain::new(p.clone(), T0);
    mine(&mut c, owner.public(), 103);
    let until = c.chain_time() + p.block_time_secs;
    for _ in 0..5 {
        let op = NodeOp::LockCreate { to: key(2).public(), amount: COIN, hash: [1; 32], until };
        let t = NodeTx::signed(&owner, p.chain_id, c.next_nonce(&owner.public()), 2 * p.min_fee, op);
        c.add_tx(t).unwrap();
    }
    mine(&mut c, key(9).public(), 1);
    let left = |c: &Chain| c.state.locks().count();
    assert_eq!(left(&c), 5);
    let mut other = Chain::new(p, T0);
    for h in 1..=c.height() {
        feed(&mut other, &[c.block_at(h).unwrap().clone()]);
    }
    let mut seen = Vec::new();
    while left(&c) > 0 {
        mine(&mut c, key(9).public(), 1);
        seen.push(left(&c));
    }
    assert!(seen.ends_with(&[3, 1, 0]), "{seen:?}");
    let branch = mine(&mut other, key(8).public(), seen.len() as u64 + 1);
    assert!(matches!(feed(&mut c, &branch).pop().unwrap(), Ok(Accepted::Reorg { .. })));
    assert_eq!((c.tip(), c.state.root()), (other.tip(), other.state.root()));
}

/// Без секрета начальный блок mainnet не вычислить, даже зная дату (J-150).
#[test]
fn genesis_secret_changes_genesis_hash() {
    use nxc_consensus::params::MAINNET;
    let at = |secret| Chain::new(nxc_consensus::Params { genesis_secret: secret, ..MAINNET }, 1_800_000_000).tip();
    assert_ne!(at([0; 32]), at([1; 32]));
    assert_eq!(at([1; 32]), at([1; 32]));
}

/// Подарок к запуску (SPEC 3.8): первый намайненный блок создаёт монеты по списку один раз, кто бы его
/// ни нашёл; смена ветки не удваивает; узел без списка такой блок не принимает.
#[test]
fn first_block_pays_launch_gifts_once() {
    use nxc_consensus::params::{LAUNCH_GIFT, RAFFLE_PRIZES};
    let prize = LAUNCH_GIFT + RAFFLE_PRIZES[0];
    let (a, b) = (key(1), key(2));
    let gifts: &'static [(PublicKey, u64)] = Box::leak(vec![(a.public(), LAUNCH_GIFT), (b.public(), prize)].into_boxed_slice());
    let p = nxc_consensus::Params { launch_gifts: gifts, ..REGTEST };
    let (mut c, mut other, mut plain) = (Chain::new(p.clone(), T0), Chain::new(p, T0), new_chain());
    assert_eq!((c.state.globals.circulating, c.tip()), (0, plain.tip()), "в начальном блоке монет нет");
    let one = mine(&mut c, key(9).public(), 1);
    let without = mine(&mut new_chain(), key(9).public(), 1);
    assert_eq!(plain.submit(one[0].clone(), one[0].header.timestamp), Err(BlockError::BadStateRoot));
    assert_eq!(c.submit(without[0].clone(), without[0].header.timestamp), Ok(Accepted::SideBranch), "та же высота — ветка в стороне");
    for (k, sum) in [(&a, LAUNCH_GIFT), (&b, prize)] {
        assert_eq!(c.state.account(&k.public()).balance, sum, "у каждого своя сумма");
    }
    let base = mine(&mut plain, key(9).public(), 1);
    assert!(base[0].header.state_root != one[0].header.state_root);
    assert_eq!(c.state.globals.circulating, plain.state.globals.circulating + LAUNCH_GIFT + prize);
    // Подарок можно тратить сразу; больше ни один блок его не платит.
    let t = pay(&c, &a, [5; 32], nxc_consensus::COIN);
    c.add_tx(t).unwrap();
    mine(&mut c, key(9).public(), 1);
    assert_eq!(c.state.account(&[5; 32]).balance, nxc_consensus::COIN);
    assert_eq!(c.state.account(&b.public()).balance, prize);
    // Чужая ветка длиннее: подарки те же, не двойные.
    let longer = mine(&mut other, key(8).public(), 4);
    feed(&mut c, &longer);
    assert_eq!(c.tip(), other.tip());
    assert_eq!((c.state.account(&a.public()).balance, c.state.account(&[5; 32]).balance), (LAUNCH_GIFT, 0));
}
