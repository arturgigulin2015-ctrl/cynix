//! Транзакции (SPEC 2.2) и их байтовый формат.
//!
//! ```text
//! COINBASE (0): chain_id u32 | type u8 | height u64 | to [32] | amount u64
//! TRANSFER (1): chain_id u32 | type u8 | from [32] | nonce u64 | fee u64 | to [32]
//!               | amount u64 | memo_len u16 | memo | signature [64]
//! TRANSFER_MULTI (10): chain_id u32 | type u8 | nonce u64 | fee u64 | to [32] | amount u64
//!               | memo_len u16 | memo | need u8 | n u8 | keys [32]×n | count u8 | (номер u8 | подпись [64])×count
//!               отправитель не пишется: это `multi_address(need, keys)` (SPEC 2.5)
//! TRANSFER_VAULT (11): chain_id u32 | type u8 | from [32] | nonce u64 | fee u64 | to [32] | amount u64
//!               | memo_len u16 | memo | act u8 | согласие [64] (только act 1) | count u8 | (ключ [32] | подпись [64])×count
//!               act: 0 — перевод, 1 — принять `to` в сейф, 2 — убрать `to` из сейфа (SPEC 2.6)
//! VAULT_CREATE (12): шапка как у NODE_* | n u8 | of u8 | max u16 | name_len u8 | name | signature [64]
//! NODE_* (2, 3, 4): chain_id u32 | type u8 | from [32] | nonce u64 | fee u64 | поля | signature [64]
//!   2 NODE_REGISTER: node_key [32] | payout [32]            (from — владелец, платит залог)
//!   3 NODE_EXIT:     node_key [32]                          (from — владелец)
//!   4 NODE_PROOF:    epoch u64 | tx_count u32 | tx_len u16 | tx | path_len u8 | path [32]…
//!                    (from — node_key; ответ на проверку хранения, SPEC 4.3, J-044)
//! ```
//! Числа — little-endian. Подпись Ed25519 — над всеми байтами до подписи (`chain_id`
//! внутри, поэтому транзакцию одной сети нельзя повторить в другой).
//! Разбор строгий: лишние или недостающие байты, неизвестный тип, длинный memo — ошибка.

use nxc_crypto::{Hash, Keypair, PublicKey, SignatureBytes, hash, multi_address, verify};

const COINBASE: u8 = 0;
const TRANSFER: u8 = 1;
const NODE_REGISTER: u8 = 2;
const NODE_EXIT: u8 = 3;
const NODE_PROOF: u8 = 4;
const OFFER_OPEN: u8 = 5;
const OFFER_CANCEL: u8 = 6;
const OFFER_TAKE: u8 = 7;
const DEAL_DONE: u8 = 8;
const NODE_REGISTER_FREE: u8 = 9;
const TRANSFER_MULTI: u8 = 10;
const TRANSFER_VAULT: u8 = 11;
const VAULT_CREATE: u8 = 12;
const LOCK_CREATE: u8 = 13;
const LOCK_CLAIM: u8 = 14;
/// Участников счёта с несколькими подписями — от 2 до стольких.
pub const MAX_MULTI_KEYS: usize = 7;
/// Подписей в действии сейфа (SPEC 2.6) — столько же, сколько `Params::vault_max_sigs`.
pub const MAX_VAULT_SIGS: usize = 100;
/// Путь Меркла в ответе узла: не длиннее (2^32 транзакций хватит с запасом).
pub const MAX_PROOF_PATH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub chain_id: u32,
    pub from: PublicKey,
    pub nonce: u64,
    pub fee: u64,
    pub to: PublicKey,
    pub amount: u64,
    pub memo: Vec<u8>,
    pub auth: Auth,
}

/// Чем подтверждён перевод.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Auth {
    /// Обычный счёт: подпись ключа `from`.
    Key(SignatureBytes),
    /// Счёт с несколькими подписями (SPEC 2.5).
    Multi(Multi),
    /// Сейф с меняющимся составом (SPEC 2.6): кто участник, знает только состояние сети.
    Vault(VaultAuth),
}

/// Что делает сейф.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultAct {
    Pay,
    /// Принять получателя (`to`) в участники; внутри — его согласие.
    Add(SignatureBytes),
    /// Убрать `to` из участников.
    Remove,
}

/// Подписи участников сейфа: (ключ, подпись), ключи по возрастанию.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultAuth {
    pub act: VaultAct,
    pub sigs: Vec<(PublicKey, SignatureBytes)>,
}

impl VaultAuth {
    /// Байты действия сейфа без memo, когда соберутся `need` подписей.
    pub fn full_size(act: &VaultAct, need: u64) -> u64 {
        TRANSFER_BASE_BYTES - 64 + 2 + if matches!(act, VaultAct::Add(_)) { 64 } else { 0 } + 96 * need
    }
}

fn consent_bytes(chain_id: u32, vault: &PublicKey) -> Vec<u8> {
    [b"cynix-join", &chain_id.to_le_bytes()[..], vault].concat()
}

/// Согласие стать участником сейфа.
pub fn sign_consent(key: &Keypair, chain_id: u32, vault: &PublicKey) -> SignatureBytes {
    key.sign(&consent_bytes(chain_id, vault))
}

/// Участники счёта и собранные подписи: (номер ключа, подпись), номера по возрастанию.
/// В блоке подписей ровно `need`; меньше — запрос, который ещё подписывают.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Multi {
    pub need: u8,
    pub keys: Vec<PublicKey>,
    pub sigs: Vec<(u8, SignatureBytes)>,
}

impl Multi {
    /// Ключи — по возрастанию и без повторов, чтобы у одного состава был один адрес.
    pub fn new(need: u8, mut keys: Vec<PublicKey>) -> Option<Self> {
        keys.sort_unstable();
        let m = Self { need, keys, sigs: vec![] };
        m.shape_ok().then_some(m)
    }

    fn shape_ok(&self) -> bool {
        (2..=MAX_MULTI_KEYS).contains(&self.keys.len())
            && (1..=self.keys.len()).contains(&usize::from(self.need))
            && self.keys.windows(2).all(|w| w[0] < w[1])
            && self.sigs.len() <= usize::from(self.need)
            && self.sigs.windows(2).all(|w| w[0].0 < w[1].0)
            && self.sigs.iter().all(|s| usize::from(s.0) < self.keys.len())
    }

    pub fn address(&self) -> PublicKey {
        multi_address(self.need, &self.keys)
    }

    /// Байты перевода без memo, когда соберутся все подписи, — за них платится комиссия.
    pub fn full_size(&self) -> u64 {
        TRANSFER_BASE_BYTES - 32 - 64 + 3 + 32 * self.keys.len() as u64 + 65 * u64::from(self.need)
    }
}

/// Действие узла (SPEC 2.2, 4.2, 4.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeOp {
    Register { node_key: PublicKey, payout: PublicKey },
    /// Бесплатный узел (J-118): без залога, выплаты — из малой доли пула узлов.
    RegisterFree { node_key: PublicKey, payout: PublicKey },
    Exit { node_key: PublicKey },
    /// Ответ на проверку хранения эпохи `epoch`: транзакция из блока вызова, число
    /// транзакций в нём и путь Меркла до его `tx_root`.
    Proof { epoch: u64, tx_count: u32, tx: Vec<u8>, path: Vec<Hash> },
    /// Рынок (SPEC 4.5, J-083) — те же подписанные транзакции с шапкой отправителя.
    /// Открыть предложение: заморозить `amount` и залог; `kind` 0 — продаю, 1 — куплю.
    OfferOpen { kind: u8, amount: u64, text: Vec<u8> },
    /// Снять непринятое предложение — монеты и залог вернутся.
    OfferCancel { offer: Hash },
    /// Принять предложение: внести такой же залог — начинается сделка.
    OfferTake { offer: Hash },
    /// Голос участника сделки: передать принявшему `pay` из замороженных. Совпали голоса — сделка закрыта.
    DealDone { offer: Hash, pay: u64 },
    /// Создать сейф с меняющимся составом (SPEC 2.6); первый участник — отправитель.
    VaultCreate { rule: (u8, u8), max: u16, name: Vec<u8> },
    /// Запереть монеты для `to` (SPEC 2.7): заберёт, показав секрет, чей SHA-256 — `hash`, до `until`.
    LockCreate { to: PublicKey, amount: u64, hash: Hash, until: u64 },
    /// Забрать запертое. `owner` — чей замок: чтобы секрет был виден в истории хозяина.
    LockClaim { lock: Hash, owner: PublicKey, secret: [u8; 32] },
}

/// Подписанная транзакция узла. Шапка как у перевода: отправитель, nonce, комиссия.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeTx {
    pub chain_id: u32,
    pub from: PublicKey,
    pub nonce: u64,
    pub fee: u64,
    pub op: NodeOp,
    pub signature: SignatureBytes,
}

/// Номер замка: от того, кто запер, и номера его транзакции.
pub fn lock_id(from: &PublicKey, nonce: u64) -> Hash {
    nxc_crypto::hash_parts(&[b"cynix-lock", from, &nonce.to_le_bytes()])
}

impl NodeTx {
    fn unsigned_bytes(&self) -> Vec<u8> {
        let mut b = self.chain_id.to_le_bytes().to_vec();
        b.push(match self.op {
            NodeOp::Register { .. } => NODE_REGISTER,
            NodeOp::RegisterFree { .. } => NODE_REGISTER_FREE,
            NodeOp::Exit { .. } => NODE_EXIT,
            NodeOp::Proof { .. } => NODE_PROOF,
            NodeOp::OfferOpen { .. } => OFFER_OPEN,
            NodeOp::OfferCancel { .. } => OFFER_CANCEL,
            NodeOp::OfferTake { .. } => OFFER_TAKE,
            NodeOp::DealDone { .. } => DEAL_DONE,
            NodeOp::VaultCreate { .. } => VAULT_CREATE,
            NodeOp::LockCreate { .. } => LOCK_CREATE,
            NodeOp::LockClaim { .. } => LOCK_CLAIM,
        });
        b.extend_from_slice(&self.from);
        b.extend_from_slice(&self.nonce.to_le_bytes());
        b.extend_from_slice(&self.fee.to_le_bytes());
        match &self.op {
            NodeOp::Register { node_key, payout } | NodeOp::RegisterFree { node_key, payout } => {
                b.extend_from_slice(node_key);
                b.extend_from_slice(payout);
            }
            NodeOp::Exit { node_key } => b.extend_from_slice(node_key),
            NodeOp::Proof { epoch, tx_count, tx, path } => {
                b.extend_from_slice(&epoch.to_le_bytes());
                b.extend_from_slice(&tx_count.to_le_bytes());
                b.extend_from_slice(&(tx.len() as u16).to_le_bytes());
                b.extend_from_slice(tx);
                b.push(path.len() as u8);
                for h in path {
                    b.extend_from_slice(h);
                }
            }
            NodeOp::OfferOpen { kind, amount, text } => {
                b.push(*kind);
                b.extend_from_slice(&amount.to_le_bytes());
                b.extend_from_slice(&(text.len() as u16).to_le_bytes());
                b.extend_from_slice(text);
            }
            NodeOp::OfferCancel { offer } | NodeOp::OfferTake { offer } => b.extend_from_slice(offer),
            NodeOp::DealDone { offer, pay } => {
                b.extend_from_slice(offer);
                b.extend_from_slice(&pay.to_le_bytes());
            }
            NodeOp::VaultCreate { rule, max, name } => {
                b.extend_from_slice(&[rule.0, rule.1]);
                b.extend_from_slice(&max.to_le_bytes());
                b.push(name.len() as u8);
                b.extend_from_slice(name);
            }
            NodeOp::LockCreate { to, amount, hash, until } => {
                b.extend_from_slice(to);
                b.extend_from_slice(&amount.to_le_bytes());
                b.extend_from_slice(hash);
                b.extend_from_slice(&until.to_le_bytes());
            }
            NodeOp::LockClaim { lock, owner, secret } => {
                b.extend_from_slice(lock);
                b.extend_from_slice(owner);
                b.extend_from_slice(secret);
            }
        }
        b
    }

    /// Номер предложения, которое откроет эта транзакция: от отправителя и nonce.
    pub fn offer_id(&self) -> Hash {
        nxc_crypto::hash_parts(&[b"offer", &self.from, &self.nonce.to_le_bytes()])
    }

    /// Номер замка, который создаст эта транзакция.
    pub fn lock_id(&self) -> Hash {
        lock_id(&self.from, self.nonce)
    }

    /// Адрес сейфа, который создаст эта транзакция. Как у счёта 2.5, он не открытый ключ.
    pub fn vault_address(&self) -> PublicKey {
        let base = nxc_crypto::hash_parts(&[b"cynix-vault", &self.from, &self.nonce.to_le_bytes()]);
        nxc_crypto::not_a_key(&base)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut b = self.unsigned_bytes();
        b.extend_from_slice(&self.signature);
        b
    }

    pub fn size(&self) -> u64 {
        self.encode().len() as u64
    }

    pub fn signed(key: &Keypair, chain_id: u32, nonce: u64, fee: u64, op: NodeOp) -> Self {
        let mut t = Self { chain_id, from: key.public(), nonce, fee, op, signature: [0; 64] };
        t.signature = key.sign(&t.unsigned_bytes());
        t
    }

    pub fn signature_ok(&self) -> bool {
        verify(&self.from, &self.unsigned_bytes(), &self.signature)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tx {
    /// Награда майнеру. Первая транзакция каждого блока, кроме genesis.
    Coinbase { chain_id: u32, height: u64, to: PublicKey, amount: u64 },
    Transfer(Transfer),
    Node(NodeTx),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    Truncated,
    TrailingBytes,
    UnknownType(u8),
    MemoTooLong(usize),
    PathTooLong(usize),
    /// Неверный состав счёта с несколькими подписями.
    BadMulti,
}

/// Перевод без memo: 4 + 1 + 32 + 8 + 8 + 32 + 8 + 2 + 64 байт.
pub const TRANSFER_BASE_BYTES: u64 = 159;
/// Coinbase: 4 + 1 + 8 + 32 + 8 байт.
pub const COINBASE_BYTES: u64 = 53;
/// Длина транзакции перед её байтами в блоке (u32).
pub const LEN_PREFIX: u64 = 4;

impl Transfer {
    /// Размер в байтах без кодирования.
    pub fn size(&self) -> u64 {
        self.memo.len() as u64
            + match &self.auth {
                Auth::Key(_) => TRANSFER_BASE_BYTES,
                Auth::Vault(v) => VaultAuth::full_size(&v.act, v.sigs.len() as u64),
                Auth::Multi(m) => m.full_size() - 65 * u64::from(m.need) + 65 * m.sigs.len() as u64,
            }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut b = self.unsigned_bytes();
        match &self.auth {
            Auth::Key(s) => b.extend_from_slice(s),
            Auth::Vault(v) => {
                b.push(v.sigs.len() as u8);
                for (k, s) in &v.sigs {
                    b.extend_from_slice(k);
                    b.extend_from_slice(s);
                }
            }
            Auth::Multi(m) => {
                b.push(m.sigs.len() as u8);
                for (i, s) in &m.sigs {
                    b.push(*i);
                    b.extend_from_slice(s);
                }
            }
        }
        b
    }

    /// Идентификатор: BLAKE3 от байтов (тот же, что у `Tx::Transfer`).
    pub fn id(&self) -> Hash {
        hash(&self.encode())
    }

    fn unsigned_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(self.size() as usize);
        b.extend_from_slice(&self.chain_id.to_le_bytes());
        match self.auth {
            Auth::Key(_) => {
                b.push(TRANSFER);
                b.extend_from_slice(&self.from);
            }
            Auth::Multi(_) => b.push(TRANSFER_MULTI),
            Auth::Vault(_) => {
                b.push(TRANSFER_VAULT);
                b.extend_from_slice(&self.from);
            }
        }
        b.extend_from_slice(&self.nonce.to_le_bytes());
        b.extend_from_slice(&self.fee.to_le_bytes());
        b.extend_from_slice(&self.to);
        b.extend_from_slice(&self.amount.to_le_bytes());
        b.extend_from_slice(&(self.memo.len() as u16).to_le_bytes());
        b.extend_from_slice(&self.memo);
        match &self.auth {
            Auth::Key(_) => {}
            Auth::Multi(m) => {
                b.extend_from_slice(&[m.need, m.keys.len() as u8]);
                for k in &m.keys {
                    b.extend_from_slice(k);
                }
            }
            Auth::Vault(v) => match &v.act {
                VaultAct::Pay => b.push(0),
                VaultAct::Add(consent) => {
                    b.push(1);
                    b.extend_from_slice(consent);
                }
                VaultAct::Remove => b.push(2),
            },
        }
        b
    }

    /// Перевод со счёта с несколькими подписями — пока без подписей.
    #[allow(clippy::too_many_arguments)]
    pub fn multi(m: Multi, chain_id: u32, nonce: u64, fee: u64, to: PublicKey, amount: u64, memo: Vec<u8>) -> Self {
        Self { chain_id, from: m.address(), nonce, fee, to, amount, memo, auth: Auth::Multi(Multi { sigs: vec![], ..m }) }
    }

    /// Счёт с несколькими подписями, если перевод с него.
    pub const fn as_multi(&self) -> Option<&Multi> {
        match &self.auth {
            Auth::Multi(m) => Some(m),
            _ => None,
        }
    }

    /// Действие сейфа — пока без подписей. Для `Add` и `Remove` `to` — участник, сумма 0.
    pub fn vault(from: PublicKey, act: VaultAct, chain_id: u32, nonce: u64, fee: u64, to: PublicKey, amount: u64) -> Self {
        Self { chain_id, from, nonce, fee, to, amount, memo: vec![], auth: Auth::Vault(VaultAuth { act, sigs: vec![] }) }
    }

    pub const fn as_vault(&self) -> Option<&VaultAuth> {
        match &self.auth {
            Auth::Vault(v) => Some(v),
            _ => None,
        }
    }

    /// Участники, чьи подписи уже есть.
    pub fn signers(&self) -> Vec<PublicKey> {
        match &self.auth {
            Auth::Key(_) => vec![self.from],
            Auth::Multi(m) => m.sigs.iter().map(|s| m.keys[usize::from(s.0)]).collect(),
            Auth::Vault(v) => v.sigs.iter().map(|s| s.0).collect(),
        }
    }

    /// Оставить ровно `need` подписей сейфа: столько требует сеть.
    pub fn trim(&mut self, need: usize) {
        if let Auth::Vault(v) = &mut self.auth {
            v.sigs.truncate(need);
        }
    }

    /// Номер запроса на подпись: не зависит от того, кто уже подписал.
    pub fn request_id(&self) -> Hash {
        hash(&self.unsigned_bytes())
    }

    /// Добавить подпись участника. `false` — не участник, уже подписал или подписей хватает.
    pub fn add_signature(&mut self, key: &Keypair) -> bool {
        let sig = key.sign(&self.unsigned_bytes());
        let m = match &mut self.auth {
            Auth::Key(_) => return false,
            Auth::Vault(v) => return put_vault_sig(v, (key.public(), sig)),
            Auth::Multi(m) => m,
        };
        let Some(i) = m.keys.iter().position(|k| *k == key.public()) else { return false };
        put_sig(m, (i as u8, sig))
    }

    /// Добрать подписи из другой копии того же запроса; `true` — появились новые.
    pub fn merge(&mut self, other: &Self) -> bool {
        let same = self.request_id() == other.request_id();
        match (&mut self.auth, &other.auth) {
            (Auth::Multi(a), Auth::Multi(b)) if same => b.sigs.iter().fold(false, |new, s| put_sig(a, *s) | new),
            (Auth::Vault(a), Auth::Vault(b)) if same => b.sigs.iter().fold(false, |new, s| put_vault_sig(a, *s) | new),
            _ => false,
        }
    }

    /// Все имеющиеся подписи верны и есть хотя бы одна (для запроса, ещё не для блока).
    pub fn request_ok(&self) -> bool {
        let msg = self.unsigned_bytes();
        let m = match &self.auth {
            Auth::Key(_) => return false,
            Auth::Vault(v) => {
                let consent = match &v.act {
                    VaultAct::Add(c) => verify(&self.to, &consent_bytes(self.chain_id, &self.from), c),
                    _ => true,
                };
                return consent && !v.sigs.is_empty() && v.sigs.len() <= MAX_VAULT_SIGS && v.sigs.windows(2).all(|w| w[0].0 < w[1].0) && v.sigs.iter().all(|(k, s)| verify(k, &msg, s));
            }
            Auth::Multi(m) => m,
        };
        m.shape_ok() && !m.sigs.is_empty() && self.from == m.address() && m.sigs.iter().all(|(i, s)| verify(&m.keys[usize::from(*i)], &msg, s))
    }

    /// Создать и подписать перевод.
    #[allow(clippy::too_many_arguments)]
    pub fn signed(key: &Keypair, chain_id: u32, nonce: u64, fee: u64, to: PublicKey, amount: u64, memo: Vec<u8>) -> Self {
        let mut t = Self { chain_id, from: key.public(), nonce, fee, to, amount, memo, auth: Auth::Key([0; 64]) };
        t.auth = Auth::Key(key.sign(&t.unsigned_bytes()));
        t
    }

    pub fn signature_ok(&self) -> bool {
        match &self.auth {
            Auth::Key(s) => verify(&self.from, &self.unsigned_bytes(), s),
            Auth::Multi(m) => m.sigs.len() == usize::from(m.need) && self.request_ok(),
            // Участники ли это и хватает ли подписей — по состоянию сети (`Chain::check_vault`).
            Auth::Vault(_) => self.request_ok(),
        }
    }
}

fn put_vault_sig(v: &mut VaultAuth, sig: (PublicKey, SignatureBytes)) -> bool {
    match v.sigs.binary_search_by_key(&sig.0, |s| s.0) {
        Err(at) if v.sigs.len() < MAX_VAULT_SIGS => {
            v.sigs.insert(at, sig);
            true
        }
        _ => false,
    }
}

/// Вставить подпись по порядку номеров; лишняя или повторная не добавляется.
fn put_sig(m: &mut Multi, sig: (u8, SignatureBytes)) -> bool {
    match m.sigs.binary_search_by_key(&sig.0, |s| s.0) {
        Err(at) if m.sigs.len() < usize::from(m.need) => {
            m.sigs.insert(at, sig);
            true
        }
        _ => false,
    }
}

impl From<Transfer> for Tx {
    fn from(t: Transfer) -> Self {
        Self::Transfer(t)
    }
}

impl From<NodeTx> for Tx {
    fn from(t: NodeTx) -> Self {
        Self::Node(t)
    }
}

impl Tx {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Coinbase { chain_id, height, to, amount } => {
                let mut b = Vec::with_capacity(COINBASE_BYTES as usize);
                b.extend_from_slice(&chain_id.to_le_bytes());
                b.push(COINBASE);
                b.extend_from_slice(&height.to_le_bytes());
                b.extend_from_slice(to);
                b.extend_from_slice(&amount.to_le_bytes());
                b
            }
            Self::Transfer(t) => t.encode(),
            Self::Node(t) => t.encode(),
        }
    }

    pub fn decode(bytes: &[u8], max_memo: usize) -> Result<Self, DecodeError> {
        let mut r = Reader(bytes);
        let chain_id = u32::from_le_bytes(r.array()?);
        let tx = match r.byte()? {
            COINBASE => Self::Coinbase { chain_id, height: r.u64()?, to: r.array()?, amount: r.u64()? },
            TRANSFER => {
                let (from, nonce, fee, to, amount) = (r.array()?, r.u64()?, r.u64()?, r.array()?, r.u64()?);
                let len = usize::from(u16::from_le_bytes(r.array()?));
                if len > max_memo {
                    return Err(DecodeError::MemoTooLong(len));
                }
                let memo = r.take(len)?.to_vec();
                Self::Transfer(Transfer { chain_id, from, nonce, fee, to, amount, memo, auth: Auth::Key(r.array()?) })
            }
            TRANSFER_VAULT => {
                let (from, nonce, fee, to, amount) = (r.array()?, r.u64()?, r.u64()?, r.array()?, r.u64()?);
                let len = usize::from(u16::from_le_bytes(r.array()?));
                if len > max_memo {
                    return Err(DecodeError::MemoTooLong(len));
                }
                let memo = r.take(len)?.to_vec();
                let act = match r.byte()? {
                    0 => VaultAct::Pay,
                    1 => VaultAct::Add(r.array()?),
                    2 => VaultAct::Remove,
                    _ => return Err(DecodeError::BadMulti),
                };
                let count = usize::from(r.byte()?);
                if count > MAX_VAULT_SIGS {
                    return Err(DecodeError::BadMulti);
                }
                let sigs = (0..count).map(|_| Ok((r.array()?, r.array()?))).collect::<Result<_, _>>()?;
                Self::Transfer(Transfer { chain_id, from, nonce, fee, to, amount, memo, auth: Auth::Vault(VaultAuth { act, sigs }) })
            }
            TRANSFER_MULTI => {
                let (nonce, fee, to, amount) = (r.u64()?, r.u64()?, r.array()?, r.u64()?);
                let len = usize::from(u16::from_le_bytes(r.array()?));
                if len > max_memo {
                    return Err(DecodeError::MemoTooLong(len));
                }
                let memo = r.take(len)?.to_vec();
                let (need, n) = (r.byte()?, usize::from(r.byte()?));
                if n > MAX_MULTI_KEYS {
                    return Err(DecodeError::BadMulti);
                }
                let keys = (0..n).map(|_| r.array()).collect::<Result<_, _>>()?;
                let count = usize::from(r.byte()?);
                if count > n {
                    return Err(DecodeError::BadMulti);
                }
                let sigs = (0..count).map(|_| Ok((r.byte()?, r.array()?))).collect::<Result<_, _>>()?;
                let m = Multi { need, keys, sigs };
                if !m.shape_ok() {
                    return Err(DecodeError::BadMulti);
                }
                Self::Transfer(Transfer { chain_id, from: m.address(), nonce, fee, to, amount, memo, auth: Auth::Multi(m) })
            }
            kind @ (NODE_REGISTER | NODE_REGISTER_FREE | NODE_EXIT | NODE_PROOF | OFFER_OPEN | OFFER_CANCEL | OFFER_TAKE | DEAL_DONE | VAULT_CREATE | LOCK_CREATE | LOCK_CLAIM) => {
                let (from, nonce, fee) = (r.array()?, r.u64()?, r.u64()?);
                let op = match kind {
                    NODE_REGISTER => NodeOp::Register { node_key: r.array()?, payout: r.array()? },
                    NODE_REGISTER_FREE => NodeOp::RegisterFree { node_key: r.array()?, payout: r.array()? },
                    NODE_EXIT => NodeOp::Exit { node_key: r.array()? },
                    OFFER_OPEN => {
                        let (kind, amount) = (r.byte()?, r.u64()?);
                        let len = usize::from(u16::from_le_bytes(r.array()?));
                        NodeOp::OfferOpen { kind, amount, text: r.take(len)?.to_vec() }
                    }
                    OFFER_CANCEL => NodeOp::OfferCancel { offer: r.array()? },
                    OFFER_TAKE => NodeOp::OfferTake { offer: r.array()? },
                    DEAL_DONE => NodeOp::DealDone { offer: r.array()?, pay: r.u64()? },
                    VAULT_CREATE => {
                        let (rule, max) = ((r.byte()?, r.byte()?), u16::from_le_bytes(r.array()?));
                        let len = usize::from(r.byte()?);
                        NodeOp::VaultCreate { rule, max, name: r.take(len)?.to_vec() }
                    }
                    LOCK_CREATE => NodeOp::LockCreate { to: r.array()?, amount: r.u64()?, hash: r.array()?, until: r.u64()? },
                    LOCK_CLAIM => NodeOp::LockClaim { lock: r.array()?, owner: r.array()?, secret: r.array()? },
                    _ => {
                        let (epoch, tx_count) = (r.u64()?, r.u32()?);
                        let len = usize::from(u16::from_le_bytes(r.array()?));
                        let tx = r.take(len)?.to_vec();
                        let n = usize::from(r.byte()?);
                        if n > MAX_PROOF_PATH {
                            return Err(DecodeError::PathTooLong(n));
                        }
                        let path = (0..n).map(|_| r.array()).collect::<Result<_, _>>()?;
                        NodeOp::Proof { epoch, tx_count, tx, path }
                    }
                };
                Self::Node(NodeTx { chain_id, from, nonce, fee, op, signature: r.array()? })
            }
            other => return Err(DecodeError::UnknownType(other)),
        };
        if !r.0.is_empty() {
            return Err(DecodeError::TrailingBytes);
        }
        Ok(tx)
    }

    /// Идентификатор транзакции: BLAKE3 от байтов.
    pub fn id(&self) -> Hash {
        hash(&self.encode())
    }

    pub fn size(&self) -> u64 {
        match self {
            Self::Coinbase { .. } => COINBASE_BYTES,
            Self::Transfer(t) => t.size(),
            Self::Node(t) => t.size(),
        }
    }

    pub const fn as_transfer(&self) -> Option<&Transfer> {
        match self {
            Self::Transfer(t) => Some(t),
            _ => None,
        }
    }

    /// Шапка подписанной транзакции: (отправитель, nonce, комиссия). У coinbase — нет.
    pub const fn signer(&self) -> Option<(PublicKey, u64, u64)> {
        match self {
            Self::Transfer(t) => Some((t.from, t.nonce, t.fee)),
            Self::Node(t) => Some((t.from, t.nonce, t.fee)),
            Self::Coinbase { .. } => None,
        }
    }

    pub fn signature_ok(&self) -> bool {
        match self {
            Self::Transfer(t) => t.signature_ok(),
            Self::Node(t) => t.signature_ok(),
            Self::Coinbase { .. } => false,
        }
    }
}

/// Читатель байтов со строгими границами.
pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if self.0.len() < n {
            return Err(DecodeError::Truncated);
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let mut a = [0; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }

    pub fn byte(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    pub fn u64(&mut self) -> Result<u64, DecodeError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    pub fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_le_bytes(self.array()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transfer(memo: usize) -> Tx {
        let k = Keypair::from_secret(&[1; 32]);
        Tx::Transfer(Transfer::signed(&k, 1, 0, 10_000, [2; 32], 5, vec![7; memo]))
    }

    #[test]
    fn roundtrip_and_sizes() {
        for memo in [0, 1, 256] {
            let t = transfer(memo);
            assert_eq!(Tx::decode(&t.encode(), 256), Ok(t.clone()));
            assert_eq!(t.size(), t.encode().len() as u64, "размер без кодирования совпадает с байтами");
            assert_eq!(t.size(), TRANSFER_BASE_BYTES + memo as u64, "перевод без memo — 159 байт");
        }
        let cb = Tx::Coinbase { chain_id: 1, height: 9, to: [3; 32], amount: 1 };
        assert_eq!(Tx::decode(&cb.encode(), 256), Ok(cb.clone()));
        assert_eq!(cb.size(), cb.encode().len() as u64);
        assert_eq!(cb.size(), COINBASE_BYTES);
    }

    #[test]
    fn strict_decoding() {
        let b = transfer(3).encode();
        assert_eq!(Tx::decode(&b[..b.len() - 1], 256), Err(DecodeError::Truncated));
        let mut long = b.clone();
        long.push(0);
        assert_eq!(Tx::decode(&long, 256), Err(DecodeError::TrailingBytes));
        assert_eq!(Tx::decode(&transfer(257).encode(), 256), Err(DecodeError::MemoTooLong(257)));
        let mut unknown = b;
        unknown[4] = 99;
        assert_eq!(Tx::decode(&unknown, 256), Err(DecodeError::UnknownType(99)));
    }

    #[test]
    fn node_txs_roundtrip_and_sign() {
        let k = Keypair::from_secret(&[3; 32]);
        for op in [
            NodeOp::Register { node_key: [1; 32], payout: [2; 32] },
            NodeOp::RegisterFree { node_key: [1; 32], payout: [2; 32] },
            NodeOp::Exit { node_key: [1; 32] },
            NodeOp::Proof { epoch: 7, tx_count: 9, tx: vec![5; 40], path: vec![[6; 32]; 4] },
            NodeOp::OfferOpen { kind: 1, amount: 5, text: "продаю".as_bytes().to_vec() },
            NodeOp::OfferCancel { offer: [3; 32] },
            NodeOp::OfferTake { offer: [3; 32] },
            NodeOp::DealDone { offer: [3; 32], pay: 4 },
            NodeOp::VaultCreate { rule: (1, 2), max: 500, name: b"jar".to_vec() },
            NodeOp::LockCreate { to: [1; 32], amount: 5, hash: [2; 32], until: 9 },
            NodeOp::LockClaim { lock: [1; 32], owner: [2; 32], secret: [3; 32] },
        ] {
            let t = Tx::Node(NodeTx::signed(&k, 1, 2, 3, op));
            assert_eq!(Tx::decode(&t.encode(), 256), Ok(t.clone()));
            assert_eq!(t.size(), t.encode().len() as u64);
            assert!(t.signature_ok());
            let Tx::Node(mut bad) = t else { unreachable!() };
            bad.fee += 1;
            assert!(!bad.signature_ok(), "подпись покрывает поля");
        }
        let long = NodeTx::signed(&k, 1, 0, 0, NodeOp::Proof { epoch: 0, tx_count: 1, tx: vec![], path: vec![[0; 32]; 33] });
        assert_eq!(Tx::decode(&Tx::Node(long).encode(), 256), Err(DecodeError::PathTooLong(33)));
    }

    #[test]
    fn multi_needs_exactly_enough_members() {
        let k: Vec<Keypair> = (1..=4).map(|i| Keypair::from_secret(&[i; 32])).collect();
        let m = Multi::new(2, k[..3].iter().map(Keypair::public).collect()).unwrap();
        assert_eq!(m, Multi::new(2, k[..3].iter().rev().map(Keypair::public).collect()).unwrap(), "порядок участников не важен");
        assert_ne!(m.address(), Multi { need: 1, ..m.clone() }.address(), "другое число подписей — другой адрес");
        assert!(!nxc_crypto::is_key(&m.address()), "адрес сейфа — не ключ: обычной подписью не открыть");

        let mut t = Transfer::multi(m.clone(), 1, 0, 20_000, [2; 32], 5, vec![7; 3]);
        assert!(!t.request_ok() && !t.signature_ok());
        assert!(!t.add_signature(&k[3]), "посторонний");
        assert!(t.add_signature(&k[2]) && !t.add_signature(&k[2]));
        assert!(t.request_ok() && !t.signature_ok(), "одной мало");
        let other = { let mut o = Transfer::multi(m.clone(), 1, 0, 20_000, [2; 32], 5, vec![7; 3]); o.add_signature(&k[0]); o };
        let id = t.request_id();
        assert!(t.merge(&other) && !t.merge(&other));
        assert!(t.signature_ok() && t.request_id() == id);
        assert!(!t.add_signature(&k[1]), "лишняя подпись не нужна");
        assert_eq!(t.size(), t.encode().len() as u64);
        assert_eq!(t.size(), m.full_size() + 3);
        let tx = Tx::Transfer(t.clone());
        assert_eq!(Tx::decode(&tx.encode(), 256), Ok(tx.clone()), "отправитель восстановлен из ключей");

        // Подделки: чужое поле, чужой состав, одна подпись под двумя номерами.
        for bad in [Transfer { amount: 6, ..t.clone() }, Transfer { chain_id: 2, ..t.clone() }, Transfer { to: [9; 32], ..t.clone() }, Transfer { from: k[0].public(), ..t.clone() }] {
            assert!(!bad.signature_ok());
        }
        let with = |f: &dyn Fn(&mut Multi)| { let mut x = m.clone(); x.sigs = t.as_multi().unwrap().sigs.clone(); f(&mut x); Transfer { from: x.address(), auth: Auth::Multi(x), ..t.clone() } };
        assert!(with(&|_| ()).signature_ok());
        for bad in [with(&|x| x.need = 1), with(&|x| x.sigs[1].1 = x.sigs[0].1), with(&|x| x.sigs[1] = x.sigs[0]), with(&|x| x.sigs.reverse()), with(&|x| x.sigs[1].0 = 9), with(&|x| x.keys[1] = [5; 32]), with(&|x| x.keys.swap(0, 1))] {
            assert!(!bad.signature_ok());
        }
        assert!(matches!(Tx::decode(&Tx::Transfer(with(&|x| x.keys.swap(0, 1))).encode(), 256), Err(DecodeError::BadMulti)));
        let keys = |n: u8| (1..=n).map(|i| [i; 32]).collect::<Vec<_>>();
        for (need, n) in [(0, 2), (3, 2), (1, 1), (2, 8)] {
            assert!(Multi::new(need, keys(n)).is_none(), "{need} из {n}");
        }
        assert!(Multi::new(1, vec![[1; 32]; 2]).is_none(), "один участник дважды");
    }

    #[test]
    fn vault_actions_roundtrip_and_sign() {
        let k: Vec<Keypair> = (1..=3).map(|i| Keypair::from_secret(&[i; 32])).collect();
        let v = [8; 32];
        let consent = sign_consent(&k[2], 1, &v);
        for act in [VaultAct::Pay, VaultAct::Add(consent), VaultAct::Remove] {
            let mut t = Transfer::vault(v, act, 1, 4, 5, k[2].public(), 0);
            assert!(!t.signature_ok(), "без подписей");
            assert!(t.add_signature(&k[1]) && t.add_signature(&k[0]) && !t.add_signature(&k[0]));
            let tx = Tx::Transfer(t.clone());
            assert!(t.signature_ok());
            assert_eq!(Tx::decode(&tx.encode(), 256), Ok(tx.clone()));
            assert_eq!(t.size(), tx.encode().len() as u64);
            assert_eq!(t.size(), VaultAuth::full_size(&act, 2));
            for bad in [Transfer { to: k[0].public(), ..t.clone() }, Transfer { from: [9; 32], ..t.clone() }, Transfer { nonce: 5, ..t.clone() }] {
                assert!(!bad.signature_ok());
            }
            let Auth::Vault(a) = &t.auth else { unreachable!() };
            let other = if act == VaultAct::Pay { VaultAct::Remove } else { VaultAct::Pay };
            assert!(!Transfer { auth: Auth::Vault(VaultAuth { act: other, sigs: a.sigs.clone() }), ..t.clone() }.signature_ok(), "действие под подписью");
        }
        // Чужое согласие или согласие на другой сейф не годится.
        for c in [sign_consent(&k[0], 1, &v), sign_consent(&k[2], 1, &[9; 32]), sign_consent(&k[2], 2, &v)] {
            let mut t = Transfer::vault(v, VaultAct::Add(c), 1, 4, 5, k[2].public(), 0);
            t.add_signature(&k[0]);
            assert!(!t.signature_ok());
        }
        assert_eq!(MAX_VAULT_SIGS as u64, nxc_consensus::params::MAINNET.vault_max_sigs);
    }

    #[test]
    fn signature_covers_every_field() {
        let Tx::Transfer(t) = transfer(2) else { unreachable!() };
        assert!(t.signature_ok());
        let tampered = [
            Transfer { amount: 6, ..t.clone() },
            Transfer { chain_id: 2, ..t.clone() },
            Transfer { to: [9; 32], ..t.clone() },
            Transfer { memo: vec![], ..t.clone() },
            Transfer { fee: 1, ..t.clone() },
        ];
        for x in tampered {
            assert!(!x.signature_ok());
        }
    }
}
