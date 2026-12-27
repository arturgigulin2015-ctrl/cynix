//! Цепь: проверка и применение блоков, выбор самой тяжёлой ветки, реорганизации.
//!
//! Проверка блока (SPEC 2–4):
//! 1. Заголовок: родитель известен, высота +1, формат `version`, метка времени (3.4),
//!    алгоритм (3.2), оба target равны рассчитанным по LWMA (3.3), размер ≤ 1 МБ, `tx_root`.
//! 2. Транзакции поверх состояния родителя: первая — coinbase ровно на долю майнера
//!    (награда 79% + 10% комиссий), переводы — подпись, nonce, комиссия ≥ обязательной,
//!    баланс. Награда блока h и доли фонда тратятся начиная с блока h + `coinbase_maturity`. Сожжённое
//!    уменьшает число монет, 12% награды копится в `node_pool`.
//! 3. `state_root` после применения равен заголовку.
//!
//! Блок на чужой ветке хранится с проверенным заголовком; транзакции проверяются, когда
//! ветка становится тяжелее и на неё переключаемся. Ветку, расходящуюся глубже
//! `max_reorg_depth` блоков, узел сам не принимает (SPEC 4.4). При переключении
//! транзакции из отброшенных блоков возвращаются в мемпул. Если блок новой ветки
//! невалиден — возвращаемся на старую.
//!
//! Узлы (SPEC 4.2, 4.3; J-044): `NODE_REGISTER` снимает залог с баланса и вносит узел в реестр,
//! `NODE_EXIT` снимает узел, залог созревает обратно владельцу через `bond_unlock` блоков.
//! `NODE_PROOF` — ответ на проверку хранения: принимается во 2-м … `proof_window`-м блоке эпохи
//! (вызов зависит от хеша 1-го блока эпохи, поэтому в нём самом ответа быть не может).
//! На последнем блоке эпохи `node_pool` делится поровну между ответившими, остаток — дальше;
//! кто мог ответить и не ответил `max_missed_epochs` эпох подряд — снимается с возвратом залога.

use std::collections::{HashMap, HashSet, VecDeque};

use nxc_consensus::Params;
use nxc_consensus::algo::{Algo, AlgoError, check_algo, lwma_solvetime};
use nxc_consensus::chainwork::{add_weight, block_weight, target_from_difficulty};
use nxc_consensus::params::LAUNCH_GIFT;
use nxc_consensus::emission::{block_reward, ceiling_fund_payment, epoch_reward, is_reward_epoch_start};
use nxc_consensus::fee::{FeeSplit, required_fee, split_fees};
use nxc_consensus::bond::node_bond;
use nxc_consensus::history::{kept_blocks, proof_heights};
use nxc_consensus::lwma::{LwmaSample, next_difficulty};
use nxc_consensus::split::{RewardSplit, node_epoch_payout, split_block_reward};
use nxc_consensus::timestamp::{TimestampError, check_timestamp, median_time_past};
use nxc_consensus::versionbits::{BLOCK_FORMAT, Deployment, DeploymentState, VOTE_BITS, signals, state_at_window, version_with_votes, window_signals};
use nxc_crypto::{Hash, Keypair, PublicKey, hash_parts};
use nxc_state::{Account, Globals, NodeEntry, State, Undo};

use crate::block::{Block, Header, root_from_path, tx_budget, tx_path, tx_root};
use crate::mempool::{Mempool, MempoolError};
use crate::tx::{LEN_PREFIX, NodeOp, NodeTx, TRANSFER_BASE_BYTES, Transfer, Tx, VaultAct};
use nxc_consensus::vault::Rule;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockError {
    Duplicate,
    UnknownParent,
    /// Родитель или сам блок уже признаны невалидными.
    KnownInvalid,
    BadHeight,
    BadFormat,
    BadAlgo,
    Timestamp(TimestampError),
    Algo(AlgoError),
    BadTarget,
    /// Работа майнера не сходится с target (или не подключена проверка там, где она обязательна).
    BadPow,
    TooBig,
    BadTxRoot,
    NoCoinbase,
    BadCoinbase,
    ExtraCoinbase,
    WrongChain,
    MemoTooLong,
    BadSignature,
    BadNonce { expected: u64, got: u64 },
    FeeTooLow { required: u64, got: u64 },
    InsufficientFunds,
    Overflow,
    BadStateRoot,
    Node(NodeError),
    /// Лёгкий блок (SPEC 3.7, проект): раньше `light_gap_secs` после родителя.
    LightTooSoon,
    /// Лёгкий блок с меткой впереди часов узла (не помечается невалидным — часы бывают разные).
    LightFromFuture,
    /// Лёгкий блок: переводов 0 или больше `light_max_txs`, или есть coinbase / транзакция узла.
    LightTxs,
}

/// Номер «алгоритма» лёгкого блока в заголовке (SPEC 3.7, проект).
pub const LIGHT_ALGO: u8 = 2;

/// Почему транзакция узла не проходит (SPEC 4.2, 4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeError {
    AlreadyRegistered,
    Unknown,
    /// Снять узел может только тот, кто внёс залог.
    NotOwner,
    /// Ответ не той эпохи или вне окна ответа.
    WrongTime,
    /// Узел зарегистрирован в этой эпохе — отвечает со следующей.
    NotYetEligible,
    AlreadyProved,
    /// Истории ещё мало — вызова в эту эпоху нет.
    NoChallenge,
    BadProof,
    /// Узел регистрируется только на адрес кошелька, с которого залог (J-107): чужой ключ не занять.
    NotOwnKey,
    /// С адреса фонда — только перевод на личный адрес вывода (J-110).
    FundOnlyToOwner,
    /// Рынок (SPEC 4.5): текст длиннее лимита, сумма 0 или неизвестный вид.
    BadOffer,
    /// У кошелька уже столько предложений и сделок, сколько можно.
    TooManyOffers,
    UnknownOffer,
    /// Предложение уже приняли (снять или принять второй раз нельзя) или ещё не приняли (голосовать рано).
    OfferTaken,
    OfferNotTaken,
    /// Своё предложение принять нельзя; голосовать могут только двое участников.
    OwnOffer,
    NotParticipant,
    /// Передать можно не больше замороженного.
    PayTooBig,
    /// Сейф (SPEC 2.6): неверные числа или название, такого сейфа нет, подписал не участник,
    /// подписей не ровно столько, сколько нужно, состав так менять нельзя.
    BadVault,
    UnknownVault,
    NotMember,
    WrongSignatures,
    BadMember,
    VaultFull,
    /// Замок (SPEC 2.7): неверные сумма, получатель или срок; такого замка нет; секрет не тот;
    /// срок вышел — монеты уже возвращаются хозяину.
    BadLock,
    UnknownLock,
    WrongSecret,
    LockExpired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accepted {
    /// Блок продолжил основную цепь.
    Extended,
    /// Блок на другой ветке, она легче — просто сохранён.
    SideBranch,
    /// Ветка стала тяжелее, переключились; `depth` — сколько обычных блоков отменено (J-151).
    Reorg { depth: u64 },
    /// Ветка тяжелее, но расходится глубже `max_reorg_depth`: не переключаемся,
    /// оператору показывается предупреждение «возможен раскол сети» (SPEC 4.4).
    DeepReorgRefused { depth: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxError {
    WrongChain,
    MemoTooLong,
    BadSignature,
    /// nonce уже использован.
    StaleNonce,
    /// nonce слишком далеко впереди: такие транзакции нельзя включить, а место они занимают.
    NonceTooFar,
    FeeTooLow { required: u64 },
    InsufficientFunds,
    Mempool(MempoolError),
    Node(NodeError),
}

struct Entry {
    block: Block,
    height: u64,
    /// Сложности [RandomX, KawPoW], по которым проверен блок.
    difficulty: [u128; 2],
    /// Вес цепи от genesis до этого блока включительно.
    work: u128,
    /// Обычных блоков от genesis (он — 0) до этого включительно: лёгкие не считаются (J-144).
    regular: u64,
    /// Метки последнего и предпоследнего обычных блоков до этого включительно.
    last: [u64; 2],
}

pub struct Chain {
    pub p: Params,
    entries: HashMap<Hash, Entry>,
    /// Основная цепь: хеш блока на каждой высоте.
    main: Vec<Hash>,
    /// Высота каждого обычного блока основной цепи: `turns[n]` — n-го. По номеру `n`, а не по высоте,
    /// идут очередь алгоритмов, созревание, эпохи и сроки: лёгкие блоки их не двигают (SPEC 3.7, J-144).
    turns: Vec<u64>,
    /// Поле `version` каждого блока основной цепи — для подсчёта голосов (SPEC 12): окно голосования
    /// длиннее окна хранения блоков. У лёгкого блока — 0: он не голосует.
    votes: Vec<u32>,
    /// Предложения, против которых голосует этот узел (SPEC 12.4). По умолчанию — за все.
    pub vote_no: HashSet<String>,
    /// Отмена последних блоков основной цепи (последний — вершина). Глубже `max_reorg_depth` обычных
    /// блоков ветку не переключаем, поэтому старые отмены не нужны и удаляются (J-052, J-151).
    undo: VecDeque<Undo>,
    pub state: State,
    pub mempool: Mempool,
    invalid: HashSet<Hash>,
    /// Архивный узел хранит тела всех блоков; обычный — только последние `history_keep_blocks`.
    pub archive: bool,
    stored_bytes: u64,
    /// Проверка работы майнера (ядро майнинга `nxc-pow`). Без неё цепь принимает блоки без
    /// работы — так моделируют сеть симулятор и тесты; узел в сети с `check_pow` обязан подключить.
    pow: Option<Box<dyn Pow>>,
}

/// Предупреждение: сеть голосует за обновление, которого нет в этой программе (SPEC 12.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateWarning {
    /// Больше половины блоков прошлого окна — за неизвестное предложение.
    Voting,
    /// Оно уже принято; новые правила — с блока `active_at`.
    LockedIn { active_at: u64 },
}

/// Что хранить о блоке для подсчёта голосов.
pub const fn vote_field(h: &Header) -> u32 {
    if h.algo == LIGHT_ALGO { 0 } else { h.version }
}

/// Проверка работы майнера (J-041). Реализация — в `nxc-pow`; цепь не знает алгоритмов.
pub trait Pow: Send {
    /// Работа заголовка сходится с его target; `seed` — ключ RandomX для этой высоты.
    fn check(&self, header: &Header, seed: &Hash) -> bool;
}

/// Награда блока по состоянию перед ним: (награда эпохи, доли награды).
fn reward_for(p: &Params, g: &Globals, height: u64) -> (u64, RewardSplit) {
    let epoch = if is_reward_epoch_start(p, height) { epoch_reward(p, g.circulating) } else { g.epoch_reward };
    (epoch, split_block_reward(p, block_reward(p, epoch, g.circulating)))
}

/// Минимальный размер перевода в блоке (длина + байты без memo).
pub const MIN_TX_IN_BLOCK: u64 = LEN_PREFIX + TRANSFER_BASE_BYTES;

/// Обязательная комиссия перевода — одно место для блока, мемпула и шаблона.
fn required_for(p: &Params, t: &Transfer, circulating: u64) -> u64 {
    required_fee(p, t.amount, t.size(), circulating)
}

/// Обязательная комиссия любой подписанной транзакции. У транзакций узла — только за размер.
fn required_tx_fee(p: &Params, t: &Tx, circulating: u64) -> u64 {
    match t {
        Tx::Transfer(t) => required_for(p, t, circulating),
        Tx::Node(n) => required_fee(p, 0, n.size(), circulating),
        Tx::Coinbase { .. } => 0,
    }
}

/// Что можно в лёгком блоке (SPEC 3.7): переводы и действия рынка (J-087) — с ними
/// предложение и сделка доходят без майнеров, как быстрый перевод.
fn light_tx(t: &Tx) -> bool {
    match t {
        Tx::Transfer(_) => true,
        Tx::Node(n) => matches!(n.op, NodeOp::OfferOpen { .. } | NodeOp::OfferCancel { .. } | NodeOp::OfferTake { .. } | NodeOp::DealDone { .. } | NodeOp::VaultCreate { .. } | NodeOp::LockCreate { .. } | NodeOp::LockClaim { .. }),
        Tx::Coinbase { .. } => false,
    }
}

fn u64_at(h: &Hash, i: usize) -> u64 {
    u64::from_le_bytes(h[i..i + 8].try_into().expect("8 байт"))
}

/// Доли награды и комиссий блока — одно место для проверки и для шаблона.
fn payout(p: &Params, g: &Globals, height: u64, fees: u64) -> (u64, RewardSplit, FeeSplit) {
    let (epoch, r) = reward_for(p, g, height);
    (epoch, r, split_fees(p, fees, g.circulating))
}

impl BlockError {
    /// Виноват ли сам заголовок (тогда блок запоминается невалидным). Не виноват:
    /// неизвестный родитель, метка «из будущего», тело, не совпавшее с `tx_root`,
    /// или слишком большое — иначе испорченная копия заблокировала бы настоящий блок
    /// (CVE-2012-2459). Ошибки транзакций — тело совпало с `tx_root`, значит блок плохой.
    const fn marks_invalid(&self) -> bool {
        !matches!(
            self,
            // BadPow: подделка ничего не стоит — запоминать каждую значит дать забить память.
            Self::UnknownParent | Self::Timestamp(TimestampError::TooFarInFuture { .. }) | Self::BadTxRoot | Self::TooBig | Self::BadPow | Self::LightFromFuture
        )
    }
}

impl Chain {
    /// Новая цепь с genesis: 0 монет, стартовые сложности из параметров.
    pub fn new(p: Params, genesis_time: u64) -> Self {
        let mut state = State::new();
        // Genesis задаёт награду первой эпохи: блоки 1–9 идут до первой границы эпохи (J-026).
        // Тестовые сети могут начинаться с монетами на счетах (J-054); они входят в выпуск.
        let mut funded = 0u64;
        for (key, atoms) in p.genesis_funds {
            state.set_account(*key, Account { balance: *atoms, nonce: 0 });
            funded += atoms;
        }
        state.set_globals(Globals { circulating: funded, epoch_reward: epoch_reward(&p, funded), ..Globals::default() });
        let d = p.initial_difficulty;
        let header = Header {
            version: BLOCK_FORMAT << 24,
            height: 0,
            prev_hash: [0; 32],
            timestamp: genesis_time,
            target_rx: target_from_difficulty(d[0]),
            target_kp: target_from_difficulty(d[1]),
            tx_root: tx_root(&[]),
            state_root: state.root(),
            algo: 0,
            nonce: 0,
            pow_extra: p.genesis_secret,
        };
        let genesis = Block { header, txs: vec![] };
        let id = genesis.hash();
        let mempool = Mempool::new(p.mempool_max_bytes);
        let mut entries = HashMap::new();
        let stored_bytes = genesis.size();
        entries.insert(id, Entry { block: genesis, height: 0, difficulty: d, work: block_weight(d[0], d[1]), regular: 0, last: [genesis_time; 2] });
        Self { p, entries, main: vec![id], turns: vec![0], votes: vec![BLOCK_FORMAT << 24], vote_no: HashSet::new(), undo: VecDeque::new(), state, mempool, invalid: HashSet::new(), archive: false, stored_bytes, pow: None }
    }

    /// Подключить проверку работы майнера.
    pub fn set_pow(&mut self, pow: Box<dyn Pow>) {
        self.pow = Some(pow);
    }

    pub const fn has_pow(&self) -> bool {
        self.pow.is_some()
    }

    /// Ключ RandomX для блока на высоте `height` после `prev`: хеш блока на высоте
    /// `(height − lag − 1)` вниз до кратной `interval` (genesis в начале), на ветке этого блока.
    pub fn rx_seed(&self, prev: &Hash, height: u64) -> Hash {
        let (i, lag) = (self.p.rx_seed_interval, self.p.rx_seed_lag);
        let seed_h = if height <= i + lag { 0 } else { (height - lag - 1) / i * i };
        let mut cur = *prev;
        while let Some(e) = self.entries.get(&cur) {
            if e.height == seed_h {
                return cur;
            }
            if self.is_main(&cur) {
                break;
            }
            cur = e.block.header.prev_hash;
        }
        self.main_id(seed_h).unwrap_or(self.main[0])
    }

    /// Поле `version` блока основной цепи (0 — лёгкий блок).
    pub fn vote_at(&self, height: u64) -> Option<u32> {
        self.votes.get(height as usize).copied()
    }

    /// Голоса «за» бит и число обычных блоков окна `window` (в текущем окне — сколько уже есть).
    pub fn window_votes(&self, window: u64, bit: u8) -> (u64, u64) {
        let w = self.p.vote_window;
        let end = ((window + 1) * w).min(self.votes.len() as u64);
        let blocks = self.votes.get((window * w) as usize..end as usize).unwrap_or(&[]);
        let regular = blocks.iter().filter(|v| **v != 0).count() as u64;
        (blocks.iter().filter(|v| signals(**v, bit)).count() as u64, regular)
    }

    /// Состояние предложения для блока `height` основной цепи (не выше следующего после вершины).
    /// Новое правило проверять в `apply`: там цепь до блока уже основная, и на другой ветке тоже.
    pub fn deployment_state(&self, d: &Deployment, height: u64) -> DeploymentState {
        state_at_window(&self.p, d, height / self.p.vote_window, |w| {
            let (yes, regular) = self.window_votes(w, d.bit);
            window_signals(&self.p, yes, regular)
        })
    }

    /// `version` следующего блока: голос «за» всё, что сейчас голосуется, кроме `vote_no`.
    fn vote_version(&self) -> u32 {
        let next = self.height() + 1;
        let yes = |d: &&Deployment| !self.vote_no.contains(d.name) && self.deployment_state(d, next) == DeploymentState::Started;
        version_with_votes(&self.p.deployments.iter().filter(yes).map(|d| d.bit).collect::<Vec<_>>())
    }

    /// Не отстала ли программа от сети: смотрит биты, которые в том окне ей неизвестны.
    pub fn update_warning(&self) -> Option<UpdateWarning> {
        let (w, lock) = (self.p.vote_window, self.p.vote_lock_in_windows);
        let now = (self.height() + 1) / w;
        let mut out = None;
        for window in now.saturating_sub(lock + 1)..now {
            for bit in 0..VOTE_BITS {
                let (yes, regular) = self.window_votes(window, bit);
                if yes * 2 <= regular {
                    continue;
                }
                let busy = |d: &&Deployment| d.bit == bit && matches!(self.deployment_state(d, window * w), DeploymentState::Started | DeploymentState::LockedIn { .. });
                if self.p.deployments.iter().any(|d| busy(&d)) {
                    continue;
                }
                if window_signals(&self.p, yes, regular) >= self.p.vote_threshold {
                    return Some(UpdateWarning::LockedIn { active_at: (window + 1 + lock) * w });
                }
                if window + 1 == now {
                    out = Some(UpdateWarning::Voting);
                }
            }
        }
        out
    }

    /// Номер последнего обычного блока основной цепи (лёгкие не считаются).
    pub fn regular(&self) -> u64 {
        self.turns.len() as u64 - 1
    }

    /// Метка последнего обычного блока: от неё идёт срок запасного выхода (SPEC 3.2).
    pub fn regular_time(&self) -> u64 {
        self.entries[&self.tip()].last[0]
    }

    /// Высота обычного блока номер `n`; будущего — самая ранняя возможная. Для показа людям.
    pub fn height_of(&self, n: u64) -> u64 {
        self.turns.get(n as usize).copied().unwrap_or_else(|| self.height() + (n - self.regular()))
    }

    /// Запись блока, чей родитель уже известен.
    fn entry(&self, block: Block, difficulty: [u128; 2], work: u128) -> Entry {
        let (h, light) = (&block.header, block.header.algo == LIGHT_ALGO);
        let (regular, last) = match self.entries.get(&h.prev_hash) {
            Some(p) if light => (p.regular, p.last),
            Some(p) => (p.regular + 1, [h.timestamp, p.last[0]]),
            // Самый старый блок с диска: родителя в памяти нет, номер — по всей цепи.
            None => (self.turns.partition_point(|t| *t <= h.height) as u64 - 1, [h.timestamp, h.timestamp.saturating_sub(self.p.block_time_secs)]),
        };
        Entry { height: h.height, block, difficulty, work, regular, last }
    }

    pub fn height(&self) -> u64 {
        self.main.len() as u64 - 1
    }

    pub fn tip(&self) -> Hash {
        *self.main.last().expect("есть genesis")
    }

    pub fn tip_header(&self) -> &Header {
        &self.entries[&self.tip()].block.header
    }

    /// Блок основной цепи; старше окна хранения — `None` (у обычного узла его в памяти нет).
    pub fn block_at(&self, height: u64) -> Option<&Block> {
        self.main.get(height as usize).and_then(|id| self.entries.get(id)).map(|e| &e.block)
    }

    /// Запись для диска: заголовок, сложности и вес цепи блока основной цепи на высоте `height`.
    pub fn record(&self, height: u64) -> Option<(&Block, [u128; 2], u128)> {
        let e = self.entries.get(self.main.get(height as usize)?)?;
        Some((&e.block, e.difficulty, e.work))
    }

    /// Сколько последних блоков основной цепи держим в памяти (`history::kept_blocks`).
    pub const fn keep_blocks(&self) -> u64 {
        kept_blocks(&self.p)
    }

    /// Снимок состояния для диска (J-052): высота и байты состояния на глубине всех хранимых
    /// отмен — после перезапуска реорганизация до `max_reorg_depth` блоков снова возможна.
    pub fn snapshot(&self) -> (u64, Vec<u8>) {
        let mut st = self.state.clone();
        for u in self.undo.iter().rev() {
            st.revert(u.clone());
        }
        (self.snapshot_height(), st.encode())
    }

    /// Высота, на которой `snapshot` сейчас снимет состояние.
    pub fn snapshot_height(&self) -> u64 {
        self.height() - self.undo.len() as u64
    }

    /// Цепь с диска (J-052): хеши основной цепи, последние блоки с их сложностями и весом,
    /// состояние на высоте `state_height`, `votes` — `vote_at` блоков до снимка. Блоки после снимка проверяются заново — как из сети.
    pub fn restore(p: Params, genesis_time: u64, ids: &[Hash], votes: &[u32], recent: Vec<(Block, [u128; 2], u128)>, state_height: u64, state: State) -> Result<Self, String> {
        let mut c = Self::new(p, genesis_time);
        if ids.first() != Some(&c.main[0]) {
            return Err("genesis на диске другой — это другая сеть".into());
        }
        let sh = usize::try_from(state_height).map_err(|_| "высота")?;
        if sh >= ids.len() {
            return Err("снимок выше цепи".into());
        }
        c.votes = votes.get(..=sh).ok_or("нет голосов старых блоков")?.to_vec();
        let turns = |v: &[u32]| (0u64..).zip(v).filter(|(_, v)| **v != 0).map(|(h, _)| h).collect::<Vec<u64>>();
        c.turns = turns(votes);
        for (block, difficulty, work) in recent {
            c.stored_bytes += block.size();
            let e = c.entry(block, difficulty, work);
            c.entries.insert(e.block.hash(), e);
        }
        c.turns = turns(&c.votes);
        let root = c.entries.get(&ids[sh]).map(|e| e.block.header.state_root).ok_or("нет блока снимка")?;
        c.state = state;
        if c.state.root() != root {
            return Err("снимок состояния не совпал с state_root".into());
        }
        c.main = ids[..=sh].to_vec();
        for (h, id) in ids.iter().enumerate().skip(sh + 1) {
            if !c.entries.contains_key(id) {
                return Err(format!("нет блока {h}"));
            }
            c.connect(*id).map_err(|e| format!("блок {h} не прошёл проверку: {e:?}"))?;
            c.tidy();
        }
        Ok(c)
    }

    /// Байт блоков на диске: все заголовки и хранимые тела.
    pub const fn stored_bytes(&self) -> u64 {
        self.stored_bytes
    }

    /// Хранится ли блок в памяти. Старые блоки у обычного узла удалены (J-030, J-052).
    pub fn has_body(&self, id: &Hash) -> bool {
        self.entries.contains_key(id)
    }

    /// Комиссия, которую кошелёк предлагает для перевода `amount` с memo длиной `memo_len`:
    /// обязательная, а если очередь длиннее блока — чуть выше той, что попадёт в следующий блок.
    pub fn suggested_fee(&self, amount: u64, memo_len: u64) -> u64 {
        let size = TRANSFER_BASE_BYTES + memo_len;
        let required = required_fee(&self.p, amount, size, self.state.globals.circulating);
        self.mempool.fee_to_enter(tx_budget(self.p.max_block_bytes), size).map_or(required, |f| f.max(required))
    }

    /// Блок по хешу; старше окна хранения — `None`.
    pub fn block(&self, id: &Hash) -> Option<&Block> {
        self.entries.get(id).map(|e| &e.block)
    }

    /// Хеш блока основной цепи на высоте `height`.
    pub fn main_id(&self, height: u64) -> Option<Hash> {
        self.main.get(height as usize).copied()
    }

    pub fn work(&self, id: &Hash) -> Option<u128> {
        self.entries.get(id).map(|e| e.work)
    }

    pub fn is_main(&self, id: &Hash) -> bool {
        self.entries.get(id).is_some_and(|e| self.main.get(e.height as usize) == Some(id))
    }

    /// Сложности следующего блока после `parent`: LWMA по предкам каждого алгоритма.
    pub fn difficulties_after(&self, parent: &Hash) -> [u128; 2] {
        if self.p.fixed_difficulty {
            return self.p.initial_difficulty;
        }
        let need = usize::try_from(self.p.lwma_window).unwrap_or(usize::MAX);
        let mut samples: [Vec<LwmaSample>; 2] = [Vec::new(), Vec::new()];
        let mut cur = *parent;
        while let Some(e) = self.entries.get(&cur).filter(|e| e.regular > 0) {
            if samples[0].len() >= need && samples[1].len() >= need {
                break;
            }
            let h = &e.block.header;
            // Лёгкий блок — не работа майнеров: LWMA его не видит, время идёт от прошлого обычного (J-144).
            if h.algo == LIGHT_ALGO {
                cur = h.prev_hash;
                continue;
            }
            let Some(parent) = self.entries.get(&h.prev_hash) else { break };
            let gp = (e.regular >= 2).then(|| h.timestamp - parent.last[1]);
            let algo = if h.algo == 0 { Algo::RandomX } else { Algo::KawPow };
            let solvetime = lwma_solvetime(&self.p, Algo::assigned(e.regular), algo, h.timestamp - parent.last[0], gp);
            samples[algo as usize].push(LwmaSample { solvetime, difficulty: e.difficulty[algo as usize] });
            cur = h.prev_hash;
        }
        for s in &mut samples {
            s.reverse();
        }
        [next_difficulty(&self.p, Algo::RandomX, &samples[0]), next_difficulty(&self.p, Algo::KawPow, &samples[1])]
    }

    fn median_time_after(&self, parent: &Hash) -> u64 {
        let mut stamps = Vec::new();
        let mut cur = *parent;
        while stamps.len() < self.p.mtp_window as usize {
            let e = &self.entries[&cur];
            stamps.push(e.block.header.timestamp);
            if e.height == 0 {
                break;
            }
            cur = e.block.header.prev_hash;
        }
        stamps.reverse();
        median_time_past(&self.p, &stamps)
    }

    /// Проверка заголовка относительно родителя. Возвращает сложности блока.
    fn check_header(&self, b: &Block, now: u64) -> Result<[u128; 2], BlockError> {
        let h = &b.header;
        if self.invalid.contains(&h.prev_hash) {
            return Err(BlockError::KnownInvalid);
        }
        let parent = self.entries.get(&h.prev_hash).ok_or(BlockError::UnknownParent)?;
        if h.height != parent.height + 1 {
            return Err(BlockError::BadHeight);
        }
        if h.version >> 24 != BLOCK_FORMAT {
            return Err(BlockError::BadFormat);
        }
        let parent_time = parent.block.header.timestamp;
        if h.algo == LIGHT_ALGO && self.p.light_blocks {
            return self.check_light(b, parent_time, now);
        }
        let algo = match h.algo {
            0 => Algo::RandomX,
            1 => Algo::KawPow,
            _ => return Err(BlockError::BadAlgo),
        };
        check_timestamp(&self.p, h.timestamp, parent_time, self.median_time_after(&h.prev_hash), now)
            .map_err(BlockError::Timestamp)?;
        check_algo(&self.p, Algo::assigned(parent.regular + 1), algo, h.timestamp - parent.last[0]).map_err(BlockError::Algo)?;
        let d = self.difficulties_after(&h.prev_hash);
        if h.target_rx != target_from_difficulty(d[0]) || h.target_kp != target_from_difficulty(d[1]) {
            return Err(BlockError::BadTarget);
        }
        if let Some(pow) = &self.pow
            && !pow.check(h, &self.rx_seed(&h.prev_hash, h.height))
        {
            return Err(BlockError::BadPow);
        }
        if b.size() > self.p.max_block_bytes {
            return Err(BlockError::TooBig);
        }
        if h.tx_root != tx_root(&b.txs) {
            return Err(BlockError::BadTxRoot);
        }
        Ok(d)
    }

    /// Проверить перевод по текущему состоянию и применить его. `sig_ok` — подпись уже
    /// проверена заранее (параллельно, `signatures_ok`).
    /// «Забрать созревающее» (J-097, только лёгкие блоки): перевод самому себе на 0 без комиссии
    /// от того, у кого есть созревающие награды. Двигает высоту сети, чтобы награды созрели
    /// без майнеров; бесплатно, потому что у такого человека часто ещё 0 доступных монет.
    pub fn is_claim(&self, t: &Tx) -> bool {
        self.p.light_blocks && self.p.light_claim && matches!(t, Tx::Transfer(x) if x.from == x.to && x.amount == 0 && x.fee == 0 && self.state.maturing_for(&x.from) > 0)
    }

    fn apply_transfer(&mut self, t: &Transfer, circulating: u64, sig_ok: bool) -> Result<(), BlockError> {
        self.apply_transfer_inner(t, circulating, sig_ok, false)
    }

    fn apply_transfer_inner(&mut self, t: &Transfer, circulating: u64, sig_ok: bool, free: bool) -> Result<(), BlockError> {
        if t.chain_id != self.p.chain_id {
            return Err(BlockError::WrongChain);
        }
        if t.memo.len() as u64 > self.p.max_memo_bytes {
            return Err(BlockError::MemoTooLong);
        }
        if !sig_ok {
            return Err(BlockError::BadSignature);
        }
        if self.p.is_fund(&t.from) && t.to != self.p.fund_owner {
            return Err(BlockError::Node(NodeError::FundOnlyToOwner));
        }
        self.check_vault(t, true).map_err(BlockError::Node)?;
        let mut from = self.state.account(&t.from);
        if t.nonce != from.nonce {
            return Err(BlockError::BadNonce { expected: from.nonce, got: t.nonce });
        }
        let required = if free { 0 } else { required_for(&self.p, t, circulating) };
        if t.fee < required {
            return Err(BlockError::FeeTooLow { required, got: t.fee });
        }
        let total = t.amount.checked_add(t.fee).ok_or(BlockError::Overflow)?;
        from.balance = from.balance.checked_sub(total).ok_or(BlockError::InsufficientFunds)?;
        from.nonce += 1;
        self.state.set_account(t.from, from);
        if let Some(v) = t.as_vault().filter(|v| v.act != VaultAct::Pay) {
            let mut vault = self.state.vault(&t.from).cloned().ok_or(BlockError::Node(NodeError::UnknownVault))?;
            match (vault.members.binary_search(&t.to), &v.act) {
                (Err(at), VaultAct::Add(_)) => vault.members.insert(at, t.to),
                (Ok(at), VaultAct::Remove) => {
                    vault.members.remove(at);
                }
                _ => return Err(BlockError::Node(NodeError::BadMember)),
            }
            self.state.set_vault(t.from, vault);
            return Ok(());
        }
        let mut to = self.state.account(&t.to);
        to.balance = to.balance.checked_add(t.amount).ok_or(BlockError::Overflow)?;
        self.state.set_account(t.to, to);
        Ok(())
    }

    /// Действие сейфа по его записи (SPEC 2.6). `full` — для блока: подписей ровно сколько нужно;
    /// иначе (запрос, который ещё подписывают) достаточно, что все подписавшие — участники.
    fn check_vault(&self, t: &Transfer, full: bool) -> Result<(), NodeError> {
        let Some(a) = t.as_vault() else { return Ok(()) };
        let v = self.state.vault(&t.from).ok_or(NodeError::UnknownVault)?;
        let rule = Rule { n: v.rule.0, of: v.rule.1 };
        let count = v.members.len() as u64;
        if !a.sigs.iter().all(|(k, _)| v.has(k)) {
            return Err(NodeError::NotMember);
        }
        if full && a.sigs.len() as u64 != rule.need(count) {
            return Err(NodeError::WrongSignatures);
        }
        match &a.act {
            VaultAct::Pay => Ok(()),
            _ if t.amount != 0 => Err(NodeError::BadMember),
            VaultAct::Add(_) => {
                let limit = if v.max == 0 { self.p.vault_max_members } else { u64::from(v.max) };
                if v.has(&t.to) || !nxc_crypto::is_key(&t.to) {
                    Err(NodeError::BadMember)
                } else if count >= limit || rule.need(count + 1) > self.p.vault_max_sigs {
                    Err(NodeError::VaultFull)
                } else {
                    Ok(())
                }
            }
            // Последнего не убрать: деньги остались бы без хозяина.
            VaultAct::Remove if !v.has(&t.to) || count < 2 => Err(NodeError::BadMember),
            VaultAct::Remove => Ok(()),
        }
    }

    /// Сколько подписей нужно сейфу сейчас; `None` — такого сейфа нет.
    pub fn vault_need(&self, vault: &PublicKey) -> Option<u64> {
        self.state.vault(vault).map(|v| Rule { n: v.rule.0, of: v.rule.1 }.need(v.members.len() as u64))
    }

    /// Залог узла, регистрирующегося в блоке `height` (по награде этого блока, SPEC 4.2).
    fn bond_at(&self, height: u64) -> u64 {
        let g = &self.state.globals;
        let (epoch, _) = reward_for(&self.p, g, height);
        node_bond(&self.p, block_reward(&self.p, epoch, g.circulating))
    }

    /// Залог, который нужен для регистрации узла в следующем блоке (для показа в кошельке и окне).
    pub fn next_bond(&self) -> u64 {
        self.bond_at(self.regular() + 1)
    }

    /// Вызов проверки хранения узла в эпохе: (высота блока вызова, зерно). Нужен 1-й блок
    /// эпохи в основной цепи. `None` — блока ещё нет или истории мало.
    pub fn node_challenge(&self, epoch: u64, node_key: &PublicKey) -> Option<(u64, Hash)> {
        let start = epoch * self.p.node_epoch;
        let (mut lo, hi) = proof_heights(&self.p, start)?;
        // Окно хранения — в высотах, а лёгкие блоки его тоже занимают: берём запас на их наибольшее число.
        if self.p.light_blocks {
            let per_turn = self.p.block_time_secs / self.p.light_gap_secs.max(1) + 2;
            let oldest = (self.turns.get(start as usize)? + per_turn * self.p.node_epoch).saturating_sub(self.p.history_keep_blocks);
            lo = lo.max(self.turns.partition_point(|h| *h < oldest) as u64);
            if lo > hi {
                return None;
            }
        }
        // Что доказывать — из блока момента проверки: пока его нет, ответ не подготовить (J-118).
        let seed = hash_parts(&[&self.turn_id(self.node_call(epoch, node_key)?)?, node_key]);
        Some((*self.turns.get((lo + u64_at(&seed, 0) % (hi - lo + 1)) as usize)?, seed))
    }

    /// Хеш обычного блока номер `n` основной цепи.
    fn turn_id(&self, n: u64) -> Option<Hash> {
        self.main_id(*self.turns.get(n as usize)?)
    }

    /// Момент проверки узла в эпохе (J-118): номер обычного блока из хеша первого блока эпохи и ключа узла —
    /// до этого блока его не знает никто, и у каждого узла он свой. Что доказывать — из хеша
    /// самого блока момента, поэтому ответ — в следующих `proof_window` блоках после него.
    pub fn node_call(&self, epoch: u64, node_key: &PublicKey) -> Option<u64> {
        let start = epoch * self.p.node_epoch;
        let span = self.p.node_epoch.saturating_sub(self.p.proof_window + 1).max(1);
        let seed = hash_parts(&[b"call", &self.turn_id(start)?, node_key]);
        Some(start + 1 + u64_at(&seed, 0) % span)
    }

    /// Правила транзакции узла поверх текущего состояния (без nonce, комиссии и баланса).
    fn check_node(&self, t: &NodeTx, height: u64) -> Result<(), NodeError> {
        if self.p.is_fund(&t.from) {
            return Err(NodeError::FundOnlyToOwner);
        }
        match &t.op {
            NodeOp::Register { node_key, .. } | NodeOp::RegisterFree { node_key, .. } => {
                if *node_key != t.from {
                    return Err(NodeError::NotOwnKey);
                }
                if self.state.node(node_key).is_some() {
                    return Err(NodeError::AlreadyRegistered);
                }
            }
            NodeOp::Exit { node_key } => {
                if self.state.node(node_key).ok_or(NodeError::Unknown)?.owner != t.from {
                    return Err(NodeError::NotOwner);
                }
            }
            NodeOp::Proof { epoch, tx_count, tx, path } => {
                let e = self.state.node(&t.from).ok_or(NodeError::Unknown)?;
                if e.registered_epoch >= *epoch {
                    return Err(NodeError::NotYetEligible);
                }
                let call = self.node_call(*epoch, &t.from).ok_or(NodeError::NoChallenge)?;
                if *epoch != height / self.p.node_epoch || height <= call || height > call + self.p.proof_window {
                    return Err(NodeError::WrongTime);
                }
                if self.state.is_proved(&t.from) {
                    return Err(NodeError::AlreadyProved);
                }
                let (h, seed) = self.node_challenge(*epoch, &t.from).ok_or(NodeError::NoChallenge)?;
                let root = self.block_at(h).ok_or(NodeError::NoChallenge)?.header.tx_root;
                let count = u64::from(*tx_count);
                if count == 0 || tx.len() as u64 > self.p.max_proof_tx_bytes {
                    return Err(NodeError::BadProof);
                }
                if root_from_path(tx, u64_at(&seed, 8) % count, count, path) != Some(root) {
                    return Err(NodeError::BadProof);
                }
            }
            NodeOp::VaultCreate { rule, max, name } => {
                let r = Rule { n: rule.0, of: rule.1 };
                let limit = if *max == 0 { self.p.vault_max_members } else { u64::from(*max) };
                let text_ok = name.len() as u64 <= self.p.vault_name_bytes && std::str::from_utf8(name).is_ok();
                // Число подписей — не больше, чем людей поместится и чем вмещает одна транзакция.
                if !r.valid() || limit > self.p.vault_max_members || !text_ok || (r.of == 0 && u64::from(r.n) > limit.min(self.p.vault_max_sigs)) {
                    return Err(NodeError::BadVault);
                }
            }
            NodeOp::LockCreate { to, amount, until, .. } => {
                // Срок в прошлом не запрещён: такой замок вернётся в том же блоке. Иначе транзакция,
                // пролежав в очереди, стала бы негодной и заняла номер навсегда.
                if *amount < self.p.lock_min_amount || *to == t.from || !nxc_crypto::is_key(to) || *until > self.chain_time() + self.p.lock_max_secs {
                    return Err(NodeError::BadLock);
                }
            }
            NodeOp::LockClaim { lock, owner, secret } => {
                let l = self.state.lock(lock).ok_or(NodeError::UnknownLock)?;
                if l.to != t.from || l.owner != *owner {
                    return Err(NodeError::NotParticipant);
                }
                if nxc_crypto::sha256(secret) != l.hash {
                    return Err(NodeError::WrongSecret);
                }
                if self.chain_time() >= l.until {
                    return Err(NodeError::LockExpired);
                }
                // Комиссию платит сам замок: у получателя монет может ещё не быть.
                if t.fee > l.amount {
                    return Err(NodeError::BadLock);
                }
            }
            NodeOp::OfferOpen { kind, amount, text } => {
                if *kind > 1 || *amount == 0 || text.len() as u64 > self.p.market_text_bytes || self.p.market_bond > self.p.market_bond_max {
                    return Err(NodeError::BadOffer);
                }
                if self.offers_of(&t.from) >= self.p.market_offers_per_wallet {
                    return Err(NodeError::TooManyOffers);
                }
            }
            NodeOp::OfferCancel { offer } => {
                let o = self.state.offer(offer).ok_or(NodeError::UnknownOffer)?;
                if o.owner != t.from {
                    return Err(NodeError::NotOwner);
                }
                if o.taker.is_some() {
                    return Err(NodeError::OfferTaken);
                }
            }
            NodeOp::OfferTake { offer } => {
                let o = self.state.offer(offer).ok_or(NodeError::UnknownOffer)?;
                if o.taker.is_some() {
                    return Err(NodeError::OfferTaken);
                }
                if o.owner == t.from {
                    return Err(NodeError::OwnOffer);
                }
                if self.offers_of(&t.from) >= self.p.market_offers_per_wallet {
                    return Err(NodeError::TooManyOffers);
                }
            }
            NodeOp::DealDone { offer, pay } => {
                let o = self.state.offer(offer).ok_or(NodeError::UnknownOffer)?;
                let taker = o.taker.ok_or(NodeError::OfferNotTaken)?;
                if t.from != o.owner && t.from != taker {
                    return Err(NodeError::NotParticipant);
                }
                if *pay > o.amount {
                    return Err(NodeError::PayTooBig);
                }
            }
        }
        Ok(())
    }

    /// Сколько предложений и сделок у кошелька сейчас (свои и принятые чужие).
    pub fn offers_of(&self, who: &PublicKey) -> u64 {
        self.state.offers().filter(|(_, o)| o.owner == *who || o.taker == Some(*who)).count() as u64
    }

    /// Комиссию принявшего (принять, голос) платит залог предложения (J-090): у покупателя
    /// монет может не быть вовсе. Пока залога хватает; не хватает — платит он сам.
    fn offer_pays_fee(&self, t: &NodeTx) -> bool {
        let (offer, take) = match &t.op {
            NodeOp::LockClaim { lock, .. } => return self.state.lock(lock).is_some_and(|l| l.to == t.from && l.amount >= t.fee),
            NodeOp::OfferTake { offer } => (offer, true),
            NodeOp::DealDone { offer, .. } => (offer, false),
            _ => return false,
        };
        self.state.offer(offer).is_some_and(|o| (if take { o.taker.is_none() && o.owner != t.from } else { o.taker == Some(t.from) }) && o.bond >= t.fee)
    }

    /// Сколько транзакция узла или рынка замораживает сверх комиссии.
    fn locked(&self, t: &NodeTx, bond: u64) -> u64 {
        match &t.op {
            NodeOp::Register { .. } => bond,
            NodeOp::RegisterFree { .. } => 0,
            NodeOp::OfferOpen { amount, .. } => amount.saturating_add(self.p.market_bond),
            NodeOp::LockCreate { amount, .. } => *amount,
            _ => 0,
        }
    }

    fn credit(&mut self, to: PublicKey, amount: u64) -> Result<(), BlockError> {
        let mut a = self.state.account(&to);
        a.balance = a.balance.checked_add(amount).ok_or(BlockError::Overflow)?;
        self.state.set_account(to, a);
        Ok(())
    }

    /// Предложения и сделки, чей срок вышел к блоку `height` (SPEC 4.5): непринятое — всё
    /// владельцу; сделка без согласия — монеты владельцу, его залог сгорает (J-088).
    /// Просроченные замки: монеты — хозяину, без транзакции и комиссии (SPEC 2.7).
    fn expire_locks(&mut self) -> Result<(), BlockError> {
        let now = self.chain_time();
        let mut due: Vec<(u64, Hash)> = self.state.locks().filter(|(_, l)| l.until <= now).map(|(k, l)| (l.until, *k)).collect();
        due.sort_unstable();
        for (_, id) in due.into_iter().take(self.p.lock_expire_per_block as usize) {
            let l = *self.state.lock(&id).expect("только что нашли");
            self.state.set_lock(id, None);
            self.credit(l.owner, l.amount)?;
        }
        Ok(())
    }

    /// Время цепи для замков: медиана последних блоков до следующего. Один майнер его не сдвинет, и оно
    /// не идёт назад. При проверке блока вершина — ещё его родитель.
    pub fn chain_time(&self) -> u64 {
        self.median_time_after(&self.tip())
    }

    fn expire_offers(&mut self, height: u64) -> Result<(), BlockError> {
        let due: Vec<(Hash, nxc_state::Offer)> = self.state.offers().filter(|(_, o)| o.expires <= height).map(|(k, o)| (*k, o.clone())).collect();
        for (id, o) in due {
            self.state.set_offer(id, None);
            if o.taker.is_none() {
                self.credit(o.owner, o.amount + o.bond)?;
            } else {
                self.credit(o.owner, o.amount)?;
                let mut g = self.state.globals;
                let burn = o.bond;
                g.circulating = g.circulating.checked_sub(burn).ok_or(BlockError::Overflow)?;
                g.burned_total += burn;
                self.state.set_globals(g);
            }
        }
        Ok(())
    }

    fn apply_node(&mut self, t: &NodeTx, circulating: u64, sig_ok: bool, height: u64, bond: u64) -> Result<(), BlockError> {
        if t.chain_id != self.p.chain_id {
            return Err(BlockError::WrongChain);
        }
        if !sig_ok {
            return Err(BlockError::BadSignature);
        }
        let mut from = self.state.account(&t.from);
        if t.nonce != from.nonce {
            return Err(BlockError::BadNonce { expected: from.nonce, got: t.nonce });
        }
        let required = required_fee(&self.p, 0, t.size(), circulating);
        if t.fee < required {
            return Err(BlockError::FeeTooLow { required, got: t.fee });
        }
        self.check_node(t, height).map_err(BlockError::Node)?;
        let locked = self.locked(t, bond);
        let from_offer = self.offer_pays_fee(t);
        if from_offer && let NodeOp::OfferTake { offer } | NodeOp::DealDone { offer, .. } = &t.op {
            let mut o = self.state.offer(offer).cloned().ok_or(BlockError::Node(NodeError::UnknownOffer))?;
            o.bond -= t.fee;
            self.state.set_offer(*offer, Some(o));
        }
        let total = if from_offer { locked } else { t.fee.checked_add(locked).ok_or(BlockError::Overflow)? };
        from.balance = from.balance.checked_sub(total).ok_or(BlockError::InsufficientFunds)?;
        from.nonce += 1;
        self.state.set_account(t.from, from);
        match &t.op {
            NodeOp::Register { node_key, payout } => {
                let e = NodeEntry { owner: t.from, payout: *payout, bond, registered_epoch: height / self.p.node_epoch, missed: 0 };
                self.state.set_node(*node_key, Some(e));
            }
            // Бесплатный узел — запись с залогом 0 (J-118).
            NodeOp::RegisterFree { node_key, payout } => {
                let e = NodeEntry { owner: t.from, payout: *payout, bond: 0, registered_epoch: height / self.p.node_epoch, missed: 0 };
                self.state.set_node(*node_key, Some(e));
            }
            NodeOp::Exit { node_key } => self.release_node(*node_key, height),
            NodeOp::Proof { .. } => self.state.set_proved(t.from, true),
            NodeOp::OfferOpen { kind, amount, text } => {
                let o = nxc_state::Offer {
                    owner: t.from,
                    kind: *kind,
                    amount: *amount,
                    bond: self.p.market_bond,
                    text: text.clone(),
                    taker: None,
                    expires: height + self.p.market_offer_blocks,
                    vote_owner: None,
                    vote_taker: None,
                };
                self.state.set_offer(t.offer_id(), Some(o));
            }
            NodeOp::VaultCreate { rule, max, name } => {
                let v = nxc_state::Vault { rule: *rule, max: *max, name: name.clone(), members: vec![t.from] };
                self.state.set_vault(t.vault_address(), v);
            }
            NodeOp::LockCreate { to, amount, hash, until } => {
                let l = nxc_state::Lock { owner: t.from, to: *to, amount: *amount, hash: *hash, until: *until };
                self.state.set_lock(t.lock_id(), Some(l));
            }
            NodeOp::LockClaim { lock, .. } => {
                let l = *self.state.lock(lock).ok_or(BlockError::Node(NodeError::UnknownLock))?;
                self.state.set_lock(*lock, None);
                self.credit(l.to, l.amount - t.fee)?;
            }
            NodeOp::OfferCancel { offer } => {
                let o = self.state.offer(offer).cloned().ok_or(BlockError::Node(NodeError::UnknownOffer))?;
                self.state.set_offer(*offer, None);
                self.credit(o.owner, o.amount + o.bond)?;
            }
            NodeOp::OfferTake { offer } => {
                let mut o = self.state.offer(offer).cloned().ok_or(BlockError::Node(NodeError::UnknownOffer))?;
                o.taker = Some(t.from);
                o.expires = height + self.p.market_deal_blocks;
                self.state.set_offer(*offer, Some(o));
            }
            NodeOp::DealDone { offer, pay } => {
                let mut o = self.state.offer(offer).cloned().ok_or(BlockError::Node(NodeError::UnknownOffer))?;
                if t.from == o.owner {
                    o.vote_owner = Some(*pay);
                } else {
                    o.vote_taker = Some(*pay);
                }
                match (o.vote_owner, o.vote_taker, o.taker) {
                    (Some(a), Some(b), Some(taker)) if a == b => {
                        // Оба согласны: принявшему — `pay`, владельцу — остаток и его залог.
                        self.state.set_offer(*offer, None);
                        self.credit(taker, a)?;
                        self.credit(o.owner, o.amount - a + o.bond)?;
                    }
                    _ => self.state.set_offer(*offer, Some(o)),
                }
            }
        }
        Ok(())
    }

    /// Снять узел с реестра; залог созреет владельцу через `bond_unlock` блоков.
    fn release_node(&mut self, node_key: PublicKey, height: u64) {
        if let Some(e) = self.state.node(&node_key) {
            self.state.set_node(node_key, None);
            self.state.set_proved(node_key, false);
            self.state.add_maturing(height + self.p.bond_unlock, e.owner, e.bond);
        }
    }

    /// Последний блок эпохи узлов: выплата ответившим поровну, учёт пропусков.
    fn end_node_epoch(&mut self, height: u64) -> Result<(), BlockError> {
        let epoch = height / self.p.node_epoch;
        let proved = self.state.proved();
        // Фонд сам доплачивает узлам (J-110): доля его баланса — в пул, если есть кому платить.
        if !proved.is_empty() {
            let fund = self.p.fund_at(height);
            let mut fa = self.state.account(&fund);
            let share = u64::try_from(u128::from(fa.balance) * u128::from(self.p.fund_node_share_bps) / 10_000).unwrap_or(0);
            if share > 0 {
                fa.balance -= share;
                self.state.set_account(fund, fa);
                let mut g = self.state.globals;
                g.node_pool += share;
                self.state.set_globals(g);
            }
        }
        let mut g = self.state.globals;
        // Два котла (J-118): бесплатным — `node_free_share_percent` пула, узлам с залогом — остальное.
        // Нет ответивших бесплатных — всё узлам с залогом; нет узлов с залогом — их доля копится.
        let (bonded, free): (Vec<PublicKey>, Vec<PublicKey>) = proved.iter().partition(|k| self.state.node(k).is_some_and(|e| e.bond > 0));
        let free_pool = if free.is_empty() { 0 } else { u64::try_from(u128::from(g.node_pool) * u128::from(self.p.node_free_share_percent) / 100).unwrap_or(0) };
        let bonded_pool = if bonded.is_empty() { 0 } else { g.node_pool - free_pool };
        let mut paid = 0u64;
        for (group, pool) in [(&bonded, bonded_pool), (&free, free_pool)] {
            let (each, _) = node_epoch_payout(pool, group.len() as u64);
            for k in group {
                let payout = self.state.node(k).map_or(*k, |e| e.payout);
                let mut a = self.state.account(&payout);
                a.balance = a.balance.checked_add(each).ok_or(BlockError::Overflow)?;
                self.state.set_account(payout, a);
                paid += each;
            }
        }
        if paid > 0 {
            g.node_pool -= paid;
            self.state.set_globals(g);
        }
        let eligible: Vec<(PublicKey, NodeEntry)> =
            self.state.nodes().filter(|(_, e)| e.registered_epoch < epoch).map(|(k, e)| (*k, *e)).collect();
        for (k, mut e) in eligible {
            let missed = if self.state.is_proved(&k) { 0 } else { e.missed + 1 };
            if missed >= self.p.max_missed_epochs {
                self.release_node(k, height);
            } else if missed != e.missed {
                e.missed = missed;
                self.state.set_node(k, Some(e));
            }
        }
        for k in proved {
            self.state.set_proved(k, false);
        }
        Ok(())
    }

    fn apply_inner(&mut self, b: &Block, check_root: bool) -> Result<(), BlockError> {
        // Сроки и эпохи — по номеру обычного блока: у лёгкого — номер обычного, который будет следующим (J-144).
        let height = self.regular() + 1;
        let mut g = self.state.globals;
        let circ = g.circulating;
        let fund = self.p.fund_at(height);
        let fund_before = self.state.account(&fund).balance;

        if b.header.algo == LIGHT_ALGO {
            return self.apply_light(b, check_root);
        }
        let Some(Tx::Coinbase { chain_id, height: cb_height, to: miner, amount }) = b.txs.first() else {
            return Err(BlockError::NoCoinbase);
        };
        if *chain_id != self.p.chain_id || *cb_height != b.header.height {
            return Err(BlockError::BadCoinbase);
        }
        let mut fees = 0u64;
        let sigs = signatures_ok(&b.txs[1..]);
        let bond = self.bond_at(height);
        for (tx, sig_ok) in b.txs[1..].iter().zip(sigs) {
            match tx {
                Tx::Transfer(t) => {
                    self.apply_transfer(t, circ, sig_ok)?;
                    fees = fees.checked_add(t.fee).ok_or(BlockError::Overflow)?;
                }
                Tx::Node(n) => {
                    self.apply_node(n, circ, sig_ok, height, bond)?;
                    fees = fees.checked_add(n.fee).ok_or(BlockError::Overflow)?;
                }
                Tx::Coinbase { .. } => return Err(BlockError::ExtraCoinbase),
            }
        }
        let (epoch, r, f) = payout(&self.p, &g, height, fees);
        // У потолка майнеру платит фонд (по балансу фонда до блока) — монет не прибавляется.
        let from_fund = ceiling_fund_payment(&self.p, circ, fund_before);
        if *amount != r.miner + f.miner + from_fund {
            return Err(BlockError::BadCoinbase);
        }
        if from_fund > 0 {
            let mut fa = self.state.account(&fund);
            fa.balance -= from_fund;
            self.state.set_account(fund, fa);
        }
        let unlock = height + self.p.coinbase_maturity;
        self.state.add_maturing(unlock, *miner, *amount);
        self.state.add_maturing(unlock, fund, r.fund + f.fund);

        g.epoch_reward = epoch;
        // Первый намайненный блок создаёт подарки по списку сети (SPEC 3.8); тратить можно сразу.
        let mut gifts = 0;
        if height == 1 {
            for to in self.p.launch_gifts {
                self.credit(*to, LAUNCH_GIFT)?;
                gifts += LAUNCH_GIFT;
            }
        }
        g.circulating = (circ + r.minted() + gifts).checked_sub(f.burned).ok_or(BlockError::Overflow)?;
        g.node_pool += r.node_pool;
        g.burned_total += f.burned;
        self.state.set_globals(g);
        if height % self.p.node_epoch == self.p.node_epoch - 1 {
            self.end_node_epoch(height)?;
        }
        self.expire_offers(height)?;
        self.expire_locks()?;

        // Созревшее к следующему блоку зачисляется в конце этого: состояние после блока h
        // уже показывает деньги, которые можно тратить в блоке h + 1.
        for (addr, amount) in self.state.take_matured(height + 1) {
            let mut a = self.state.account(&addr);
            a.balance = a.balance.checked_add(amount).ok_or(BlockError::Overflow)?;
            self.state.set_account(addr, a);
        }

        if check_root && self.state.root() != b.header.state_root {
            return Err(BlockError::BadStateRoot);
        }
        Ok(())
    }

    /// Применить блок к состоянию (оно должно быть состоянием родителя).
    fn apply(&mut self, b: &Block, check_root: bool) -> Result<Undo, BlockError> {
        self.state.begin();
        match self.apply_inner(b, check_root) {
            Ok(()) => Ok(self.state.commit()),
            Err(e) => {
                self.state.abort();
                Err(e)
            }
        }
    }

    fn connect(&mut self, id: Hash) -> Result<(), BlockError> {
        let block = self.entries[&id].block.clone();
        let undo = self.apply(&block, true)?;
        self.main.push(id);
        self.votes.push(vote_field(&block.header));
        if block.header.algo != LIGHT_ALGO {
            self.turns.push(block.header.height);
        }
        self.undo.push_back(undo);
        self.prune();
        for t in &block.txs {
            if let Some((from, _, _)) = t.signer() {
                self.mempool.remove(&t.id());
                let next = self.state.account(&from).nonce;
                self.mempool.drop_stale(&from, next);
            }
        }
        // Замок просрочен или исчез при смене ветки: забрать уже нельзя, а номер в очереди занят.
        let height = self.regular() + 1;
        let dead: Vec<Hash> = self.mempool.by_priority()
            .filter(|(_, t)| matches!(t, Tx::Node(n) if matches!(n.op, NodeOp::LockClaim { .. }) && self.check_node(n, height).is_err()))
            .map(|(_, t)| t.id())
            .collect();
        for id in dead {
            self.mempool.remove(&id);
        }
        Ok(())
    }

    /// Убрать из памяти блок, вышедший из окна хранения (J-030, J-052): заголовки всех блоков
    /// узел хранит на диске, в памяти остаются только хеши основной цепи.
    fn prune(&mut self) {
        let tip = self.height();
        let keep = self.keep_blocks();
        if self.archive || tip <= keep {
            return;
        }
        let old = tip - keep;
        if old > 0
            && let Some(e) = self.entries.remove(&self.main[old as usize])
        {
            self.stored_bytes -= e.block.size();
        }
    }

    /// Уборка после принятого блока или смены ветки: лишние отмены, раз в 1000 блоков — отжившие
    /// боковые ветки. Не во время смены ветки: если она сорвётся, понадобится всё старое (J-151).
    fn tidy(&mut self) {
        let floor = self.turns[self.regular().saturating_sub(self.p.max_reorg_depth + 1) as usize];
        let need = (self.height() - floor) as usize;
        while self.undo.len() > need {
            self.undo.pop_front();
        }
        let (tip, keep) = (self.height(), self.keep_blocks());
        if self.archive || tip <= keep || !tip.is_multiple_of(1_000) {
            return;
        }
        // Боковая ветка живёт или уходит целиком: в живой нельзя оставить дыру — по ней ходят к развилке.
        let mut live: HashSet<Hash> = HashSet::new();
        for (id, e) in &self.entries {
            if e.regular + self.p.max_reorg_depth < self.regular() || self.is_main(id) {
                continue;
            }
            let (mut path, mut cur) = (Vec::new(), *id);
            let whole = loop {
                if live.contains(&cur) {
                    break true;
                }
                let Some(x) = self.entries.get(&cur) else { break false };
                if self.is_main(&cur) {
                    // Развилка у края хранения: скоро её блоков не станет, такую ветку не держим.
                    break x.height + keep / 2 > tip;
                }
                path.push(cur);
                cur = x.block.header.prev_hash;
            };
            if whole {
                live.extend(path);
            }
        }
        let main = &self.main;
        let mut freed = 0;
        self.entries.retain(|id, e| {
            let stay = main.get(e.height as usize) == Some(id) || live.contains(id);
            if !stay {
                freed += e.block.size();
            }
            stay
        });
        self.stored_bytes -= freed;
    }

    fn disconnect(&mut self) -> Hash {
        let id = self.main.pop().expect("genesis не отменяется");
        self.votes.pop();
        while self.turns.last().is_some_and(|h| *h >= self.main.len() as u64) {
            self.turns.pop();
        }
        let undo = self.undo.pop_back().expect("отмена есть: глубже max_reorg_depth не откатываем");
        self.state.revert(undo);
        id
    }

    /// Убрать блок и запомнить его невалидным.
    fn forget_invalid(&mut self, id: &Hash) {
        if let Some(e) = self.entries.remove(id) {
            self.stored_bytes -= e.block.size();
        }
        self.invalid.insert(*id);
    }

    /// Принять блок из сети. `now` — часы узла.
    pub fn submit(&mut self, block: Block, now: u64) -> Result<Accepted, BlockError> {
        let id = block.hash();
        if self.entries.contains_key(&id) {
            return Err(BlockError::Duplicate);
        }
        if self.invalid.contains(&id) {
            return Err(BlockError::KnownInvalid);
        }
        let d = match self.check_header(&block, now) {
            Ok(d) => d,
            Err(e) => {
                if e.marks_invalid() {
                    self.invalid.insert(id);
                }
                return Err(e);
            }
        };
        let parent = block.header.prev_hash;
        // Лёгкий блок ничего не весит (SPEC 3.7): в выборе ветки не участвует.
        let work = if block.header.algo == LIGHT_ALGO { self.entries[&parent].work } else { add_weight(self.entries[&parent].work, block_weight(d[0], d[1])) };
        self.stored_bytes += block.size();
        let e = self.entry(block, d, work);
        self.entries.insert(id, e);

        let tip = self.tip();
        if parent == tip {
            if let Err(e) = self.connect(id) {
                self.forget_invalid(&id);
                return Err(e);
            }
            self.tidy();
            return Ok(Accepted::Extended);
        }
        if work <= self.entries[&tip].work {
            return Ok(Accepted::SideBranch);
        }

        // Ветка тяжелее: от нового блока назад до основной цепи.
        let mut branch = vec![id];
        let mut cur = parent;
        while !self.is_main(&cur) {
            branch.push(cur);
            match self.entries.get(&cur) {
                Some(e) => cur = e.block.header.prev_hash,
                // Развилка старше окна хранения.
                None => return Ok(Accepted::DeepReorgRefused { depth: self.regular() }),
            }
        }
        branch.reverse();
        let (fork_height, fork_regular) = (self.entries[&cur].height, self.entries[&cur].regular);
        // Глубина — в обычных блоках: лёгкие запас не съедают (J-151). Отмен может не хватить,
        // если недавно уже переключились на более короткую ветку.
        let depth = self.regular() - fork_regular;
        if depth > self.p.max_reorg_depth || self.height() - fork_height > self.undo.len() as u64 {
            return Ok(Accepted::DeepReorgRefused { depth });
        }
        self.reorg(fork_height, &branch)?;
        self.tidy();
        Ok(Accepted::Reorg { depth })
    }

    fn reorg(&mut self, fork_height: u64, branch: &[Hash]) -> Result<(), BlockError> {
        let mut old = Vec::new();
        while self.height() > fork_height {
            old.push(self.disconnect());
        }
        for (i, id) in branch.iter().enumerate() {
            if let Err(e) = self.connect(*id) {
                // Невалидный блок: он и все блоки после него на этой ветке — плохие.
                for bad in &branch[i..] {
                    self.forget_invalid(bad);
                }
                for _ in 0..i {
                    self.disconnect();
                }
                for id in old.iter().rev() {
                    self.connect(*id).expect("старая ветка была валидной");
                }
                return Err(e);
            }
        }
        // Транзакции отброшенных блоков — снова в мемпул (что уже не проходит, отсеется).
        for id in old.iter().rev() {
            let txs: Vec<Tx> = self.entries[id].block.txs.iter().filter(|t| t.signer().is_some()).cloned().collect();
            for t in txs {
                let _ = self.add_tx(t);
            }
        }
        Ok(())
    }

    /// Принять транзакцию (перевод или транзакцию узла) в мемпул.
    pub fn add_tx(&mut self, t: impl Into<Tx>) -> Result<Hash, TxError> {
        let tx = t.into();
        let Some((from, nonce, fee)) = tx.signer() else { return Err(TxError::WrongChain) };
        let chain_id = match &tx {
            Tx::Transfer(t) => t.chain_id,
            Tx::Node(n) => n.chain_id,
            Tx::Coinbase { chain_id, .. } => *chain_id,
        };
        if chain_id != self.p.chain_id {
            return Err(TxError::WrongChain);
        }
        if tx.as_transfer().is_some_and(|t| t.memo.len() as u64 > self.p.max_memo_bytes) {
            return Err(TxError::MemoTooLong);
        }
        if tx.as_transfer().is_some_and(|t| self.p.is_fund(&t.from) && t.to != self.p.fund_owner) {
            return Err(TxError::Node(NodeError::FundOnlyToOwner));
        }
        let acc = self.state.account(&from);
        if nonce < acc.nonce {
            return Err(TxError::StaleNonce);
        }
        if nonce > acc.nonce + self.p.mempool_max_nonce_gap {
            return Err(TxError::NonceTooFar);
        }
        let required = if self.is_claim(&tx) { 0 } else { required_tx_fee(&self.p, &tx, self.state.globals.circulating) };
        if fee < required {
            return Err(TxError::FeeTooLow { required });
        }
        if let Some(t) = tx.as_transfer() {
            self.check_vault(t, true).map_err(TxError::Node)?;
            // Действия сейфа — по одному: после смены состава следующее могло бы застрять с
            // негодными подписями и занять номер.
            if t.as_vault().is_some() && nonce != acc.nonce {
                return Err(TxError::NonceTooFar);
            }
        }
        let height = self.regular() + 1;
        if let Tx::Node(n) = &tx {
            self.check_node(n, height).map_err(TxError::Node)?;
        }
        if nonce == acc.nonce && self.cost(&tx, self.bond_at(height)) > acc.balance {
            return Err(TxError::InsufficientFunds);
        }
        if !tx.signature_ok() {
            return Err(TxError::BadSignature);
        }
        self.mempool.insert(tx).map_err(TxError::Mempool)
    }

    /// Следующий nonce отправителя с учётом его транзакций, уже ждущих в мемпуле.
    pub fn next_nonce(&self, who: &PublicKey) -> u64 {
        let mut n = self.state.account(who).nonce;
        while self.mempool.by_sender_nonce(who, n).is_some() {
            n += 1;
        }
        n
    }

    /// История счёта `who` для кошелька: транзакции, где он отправитель или получатель
    /// (coinbase, перевод, транзакция узла), от новых к старым — `(высота, метка блока, транзакция)`.
    /// Сначала ждущие в мемпуле (высота 0), если `before == 0`; дальше блоки ниже `before`
    /// (0 — от вершины). Блок не режется пополам: последний блок отдаётся целиком, даже если
    /// записей станет чуть больше `limit` — так следующая страница «ниже высоты» ничего не теряет.
    /// Блоки старше окна хранения узла не видны.
    pub fn history(&self, who: &PublicKey, before: u64, limit: usize) -> Vec<(u64, u64, Tx)> {
        let mut out = Vec::new();
        if before == 0 {
            let mut n = self.state.account(who).nonce;
            while let Some((_, t)) = self.mempool.by_sender_nonce(who, n) {
                out.push((0, 0, t.clone()));
                n += 1;
            }
            out.reverse();
        }
        let top = if before == 0 { self.height() } else { before.saturating_sub(1).min(self.height()) };
        for h in (0..=top).rev() {
            if out.len() >= limit {
                break;
            }
            let Some(b) = self.block_at(h) else { break };
            for t in b.txs.iter().rev() {
                let mine = match t {
                    Tx::Coinbase { to, .. } => to == who,
                    Tx::Transfer(x) => &x.from == who || &x.to == who,
                    Tx::Node(x) => &x.from == who || match &x.op {
                        NodeOp::LockCreate { to, .. } => to == who,
                        NodeOp::LockClaim { owner, .. } => owner == who,
                        _ => false,
                    },
                };
                if mine {
                    out.push((h, b.header.timestamp, t.clone()));
                }
            }
        }
        out
    }

    /// Ответ на проверку хранения для узла `node` в эпохе следующего блока — узел собирает
    /// его сам из своих блоков. `None` — сейчас не нужен (не в реестре, уже ответил, вне окна).
    pub fn storage_proof(&self, node: &Keypair) -> Option<NodeTx> {
        let (key, height) = (node.public(), self.regular() + 1);
        let epoch = height / self.p.node_epoch;
        let e = self.state.node(&key)?;
        let call = self.node_call(epoch, &key)?;
        if e.registered_epoch >= epoch || self.state.is_proved(&key) || height <= call || height > call + self.p.proof_window {
            return None;
        }
        let (h, seed) = self.node_challenge(epoch, &key)?;
        let txs = &self.block_at(h)?.txs;
        let count = txs.len() as u64;
        if count == 0 {
            return None; // тело блока удалено — этот узел не хранит историю
        }
        let i = u64_at(&seed, 8) % count;
        let op = NodeOp::Proof { epoch, tx_count: count as u32, tx: txs[i as usize].encode(), path: tx_path(txs, i as usize) };
        let nonce = self.next_nonce(&key);
        let size = NodeTx::signed(node, self.p.chain_id, nonce, 0, op.clone()).size();
        Some(NodeTx::signed(node, self.p.chain_id, nonce, required_fee(&self.p, 0, size, self.state.globals.circulating), op))
    }

    /// Сколько транзакция снимает с баланса отправителя.
    fn cost(&self, t: &Tx, bond: u64) -> u64 {
        match t {
            Tx::Transfer(t) => t.amount.saturating_add(t.fee),
            Tx::Node(n) if self.offer_pays_fee(n) => self.locked(n, bond),
            Tx::Node(n) => n.fee.saturating_add(self.locked(n, bond)),
            Tx::Coinbase { .. } => 0,
        }
    }

    /// Шаблон блока на вершине основной цепи (SPEC 3.6): транзакции из мемпула по
    /// убыванию комиссии с учётом nonce, баланса и размера. Метку и алгоритм выбирает майнер.
    pub fn template(&mut self, miner: PublicKey, timestamp: u64, algo: Algo) -> Block {
        // Транзакции узлов проверяются по состоянию до блока; если вместе они всё же не
        // сходятся (редкость), блок собирается без них — переводы важнее.
        self.build_template(miner, timestamp, algo, true, false).unwrap_or_else(|| {
            self.build_template(miner, timestamp, algo, false, false).expect("шаблон из проверенных переводов")
        })
    }

    /// Заготовка лёгкого блока (SPEC 3.7, проект): только переводы с доплатой за срочность,
    /// без coinbase. `None` — лёгкие блоки выключены или подходящих переводов нет.
    pub fn light_template(&mut self, timestamp: u64) -> Option<Block> {
        if !self.p.light_blocks {
            return None;
        }
        self.build_template([0; 32], timestamp, Algo::RandomX, false, true)
    }

    /// Сколько транзакций (переводов и действий рынка) каждого отправителя было в лёгких блоках за `light_window_secs`
    /// до метки `ts` на ветке, кончающейся блоком `parent` (J-066).
    fn recent_light(&self, parent: &Hash, ts: u64) -> HashMap<PublicKey, u64> {
        let mut out = HashMap::new();
        let from = ts.saturating_sub(self.p.light_window_secs);
        let mut cur = *parent;
        while let Some(e) = self.entries.get(&cur) {
            let h = &e.block.header;
            if e.height == 0 || h.timestamp < from {
                break;
            }
            if h.algo == LIGHT_ALGO {
                for t in &e.block.txs {
                    if let Some((from, _, _)) = t.signer() {
                        *out.entry(from).or_insert(0) += 1;
                    }
                }
            }
            cur = h.prev_hash;
        }
        out
    }

    /// Доплата за срочность при `count` прошлых быстрых переводах отправителя.
    fn light_surcharge(&self, count: u64) -> u64 {
        let pct = 100 + self.p.light_escalation_percent.saturating_mul(count);
        u64::try_from(u128::from(self.p.light_surcharge) * u128::from(pct) / 100).unwrap_or(u64::MAX)
    }

    /// Комиссия быстрого перевода (обычная + растущая доплата) для отправителя прямо сейчас:
    /// считаются его переводы в лёгких блоках и уже ждущие в очереди.
    pub fn light_fee(&self, from: &PublicKey, amount: u64, now: u64) -> u64 {
        let recent = self.recent_light(&self.tip(), now).get(from).copied().unwrap_or(0);
        let pending = self.mempool.count_from(from) as u64;
        let base = required_fee(&self.p, amount, TRANSFER_BASE_BYTES, self.state.globals.circulating);
        base + self.light_surcharge(recent + pending)
    }

    /// Запрос на подпись (SPEC 2.5) ещё имеет смысл: наша сеть, номер не использован, денег на счёте
    /// хватает. Пустые счета не занимают место на узле.
    pub fn request_open(&self, t: &Transfer) -> bool {
        let a = self.state.account(&t.from);
        t.chain_id == self.p.chain_id
            && t.nonce >= a.nonce
            && t.nonce - a.nonce <= self.p.mempool_max_nonce_gap
            && a.balance >= t.amount.saturating_add(t.fee)
            && (!self.p.is_fund(&t.from) || t.to == self.p.fund_owner)
            && self.check_vault(t, false).is_ok()
    }

    /// Работа лёгкого блока: BLAKE3 заголовка (хеш блока) не больше target лёгкой сложности.
    pub fn light_pow_ok(&self, h: &Header) -> bool {
        h.hash() <= target_from_difficulty(self.p.light_difficulty)
    }

    fn check_light(&self, b: &Block, parent_time: u64, now: u64) -> Result<[u128; 2], BlockError> {
        let h = &b.header;
        if h.timestamp < parent_time + self.p.light_gap_secs {
            return Err(BlockError::LightTooSoon);
        }
        if h.timestamp > now.saturating_add(5) {
            return Err(BlockError::LightFromFuture);
        }
        let d = self.difficulties_after(&h.prev_hash);
        if h.target_rx != target_from_difficulty(d[0]) || h.target_kp != target_from_difficulty(d[1]) {
            return Err(BlockError::BadTarget);
        }
        if !self.light_pow_ok(h) {
            return Err(BlockError::BadPow);
        }
        if b.size() > self.p.max_block_bytes {
            return Err(BlockError::TooBig);
        }
        if h.tx_root != tx_root(&b.txs) {
            return Err(BlockError::BadTxRoot);
        }
        if b.txs.is_empty() || b.txs.len() as u64 > self.p.light_max_txs || !b.txs.iter().all(light_tx) {
            return Err(BlockError::LightTxs);
        }
        let mut per: HashMap<PublicKey, u64> = HashMap::new();
        for t in &b.txs {
            if let Some((from, _, _)) = t.signer() {
                let n = per.entry(from).or_insert(0);
                *n += 1;
                if *n > self.p.light_max_per_sender {
                    return Err(BlockError::LightTxs);
                }
            }
        }
        Ok(d)
    }

    /// Лёгкий блок: переводы с доплатой, вся комиссия сжигается, награды нет. Созревание, эпохи
    /// и сроки не двигает (J-144): иначе дешёвые блоки отбирали бы у узлов время ответить.
    fn apply_light(&mut self, b: &Block, check_root: bool) -> Result<(), BlockError> {
        let height = self.regular() + 1;
        let mut g = self.state.globals;
        let circ = g.circulating;
        let mut fees = 0u64;
        let sigs = signatures_ok(&b.txs);
        let mut count = self.recent_light(&b.header.prev_hash, b.header.timestamp);
        let bond = self.bond_at(height);
        for (tx, sig_ok) in b.txs.iter().zip(sigs) {
            let Some((from, _, fee)) = tx.signer().filter(|_| light_tx(tx)) else { return Err(BlockError::LightTxs) };
            let k = count.entry(from).or_insert(0);
            let claim = self.is_claim(tx);
            let required = if claim { 0 } else { required_tx_fee(&self.p, tx, circ) + self.light_surcharge(*k) };
            *k += 1;
            if fee < required {
                return Err(BlockError::FeeTooLow { required, got: fee });
            }
            match tx {
                Tx::Transfer(t) => self.apply_transfer_inner(t, circ, sig_ok, claim)?,
                Tx::Node(n) => self.apply_node(n, circ, sig_ok, height, bond)?,
                Tx::Coinbase { .. } => return Err(BlockError::LightTxs),
            }
            fees = fees.checked_add(fee).ok_or(BlockError::Overflow)?;
        }
        g.circulating = circ.checked_sub(fees).ok_or(BlockError::Overflow)?;
        g.burned_total += fees;
        self.state.set_globals(g);
        self.expire_locks()?;
        if check_root && self.state.root() != b.header.state_root {
            return Err(BlockError::BadStateRoot);
        }
        Ok(())
    }

    fn build_template(&mut self, miner: PublicKey, timestamp: u64, algo: Algo, with_nodes: bool, light: bool) -> Option<Block> {
        let tip = self.tip();
        // `turn` — номер обычного блока (сроки, эпохи), `height` — место в цепи.
        let (height, turn) = (self.height() + 1, self.regular() + 1);
        let d = self.difficulties_after(&tip);
        let circ = self.state.globals.circulating;
        let bond = self.bond_at(turn);

        let mut budget = tx_budget(self.p.max_block_bytes);
        let mut accounts: HashMap<PublicKey, Account> = HashMap::new();
        let mut touched_nodes: HashSet<PublicKey> = HashSet::new();
        let mut picked: Vec<Tx> = Vec::new();
        let mut fees = 0u64;
        let mut light_count = if light { self.recent_light(&tip, timestamp) } else { HashMap::new() };
        let mut in_block: HashMap<PublicKey, u64> = HashMap::new();
        for (_, first) in self.mempool.by_priority() {
            if budget < MIN_TX_IN_BLOCK || (light && picked.len() as u64 >= self.p.light_max_txs) {
                break;
            }
            let Some((sender, _, _)) = first.signer() else { continue };
            // Берём транзакцию и сразу следующие по nonce того же отправителя. Уже взятые
            // пропускаются сами: их nonce меньше текущего у отправителя.
            let mut next = Some(first);
            while let Some(t) = next.take() {
                let Some((_, nonce, fee)) = t.signer() else { break };
                let acc = accounts.entry(sender).or_insert_with(|| self.state.account(&sender));
                let size = LEN_PREFIX + t.size();
                let total = self.cost(t, bond);
                let surcharge = if light { self.light_surcharge(light_count.get(&sender).copied().unwrap_or(0)) } else { 0 };
                let light_full = light
                    && (picked.len() as u64 >= self.p.light_max_txs
                        || !light_tx(t)
                        || in_block.get(&sender).copied().unwrap_or(0) >= self.p.light_max_per_sender);
                if light_full || nonce != acc.nonce || total > acc.balance || (fee < required_tx_fee(&self.p, t, circ) + surcharge && !(light && self.is_claim(t))) || size > budget {
                    break;
                }
                // Состав сейфа мог смениться, пока действие ждало; после смены состава подписи
                // следующих проверяются уже по новой записи — им в следующий блок.
                if t.as_transfer().is_some_and(|t| self.check_vault(t, true).is_err()) || touched_nodes.contains(&sender) && t.as_transfer().is_some_and(|t| t.as_vault().is_some()) {
                    break;
                }
                if t.as_transfer().and_then(Transfer::as_vault).is_some_and(|v| v.act != VaultAct::Pay) {
                    touched_nodes.insert(sender);
                }
                if let Tx::Node(n) = t {
                    // Одна транзакция на ключ узла, на предложение и (для открытия и принятия) на кошелёк
                    // в блоке: проверка идёт по состоянию до блока, так они не столкнутся.
                    let keys: Vec<PublicKey> = match &n.op {
                        NodeOp::Register { node_key, .. } | NodeOp::RegisterFree { node_key, .. } | NodeOp::Exit { node_key } => vec![*node_key],
                        NodeOp::Proof { .. } => vec![n.from],
                        NodeOp::OfferOpen { .. } => vec![hash_parts(&[b"market", &n.from])],
                        NodeOp::OfferTake { offer } => vec![hash_parts(&[b"market", &n.from]), *offer],
                        NodeOp::OfferCancel { offer } => vec![*offer],
                        // Адрес нового сейфа — от отправителя и nonce, столкнуться не с чем.
                        NodeOp::VaultCreate { .. } | NodeOp::LockCreate { .. } => vec![],
                        NodeOp::LockClaim { lock, .. } => vec![*lock],
                        // Голоса двух участников могут войти в один блок; два голоса одного — нет.
                        NodeOp::DealDone { offer, .. } => vec![hash_parts(&[b"vote", offer, &n.from])],
                    };
                    if !(with_nodes || light) || self.check_node(n, turn).is_err() || keys.iter().any(|k| touched_nodes.contains(k)) {
                        break;
                    }
                    touched_nodes.extend(keys);
                }
                if light {
                    *light_count.entry(sender).or_insert(0) += 1;
                    *in_block.entry(sender).or_insert(0) += 1;
                }
                acc.balance -= total;
                acc.nonce += 1;
                budget -= size;
                fees += fee;
                picked.push(t.clone());
                next = self.mempool.by_sender_nonce(&sender, acc.nonce).map(|(_, x)| x);
            }
        }

        let txs = if light {
            if picked.is_empty() {
                return None;
            }
            picked
        } else {
            let (_, r, f) = payout(&self.p, &self.state.globals, turn, fees);
            let from_fund = ceiling_fund_payment(&self.p, circ, self.state.account(&self.p.fund_at(turn)).balance);
            let mut txs = vec![Tx::Coinbase { chain_id: self.p.chain_id, height, to: miner, amount: r.miner + f.miner + from_fund }];
            txs.extend(picked);
            txs
        };
        let header = Header {
            version: if light { BLOCK_FORMAT << 24 } else { self.vote_version() },
            height,
            prev_hash: tip,
            timestamp,
            target_rx: target_from_difficulty(d[0]),
            target_kp: target_from_difficulty(d[1]),
            tx_root: tx_root(&txs),
            state_root: [0; 32],
            algo: if light { LIGHT_ALGO } else { algo as u8 },
            nonce: 0,
            pow_extra: [0; 32],
        };
        let mut block = Block { header, txs };
        let undo = self.apply(&block, false).ok()?;
        block.header.state_root = self.state.root();
        self.state.revert(undo);
        Some(block)
    }
}

/// Подписи переводов на всех ядрах (J-040): подпись — самая дорогая часть проверки блока
/// (~6000 штук в полном блоке), а друг от друга они не зависят. Результат — по порядку `txs`,
/// поэтому проверка блока и её ошибки те же, что при проверке по одной.
fn signatures_ok(txs: &[Tx]) -> Vec<bool> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = txs.len().div_ceil(threads).max(64);
    std::thread::scope(|s| {
        let parts: Vec<_> = txs
            .chunks(chunk)
            .map(|c| s.spawn(move || c.iter().map(Tx::signature_ok).collect::<Vec<bool>>()))
            .collect();
        parts.into_iter().flat_map(|h| h.join().expect("поток проверки подписей")).collect()
    })
}
