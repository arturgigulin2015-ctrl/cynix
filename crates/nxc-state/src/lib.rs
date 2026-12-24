//! Состояние Cynix (SPEC 2.3): счета, глобальные поля, награды, которые ещё созревают.
//!
//! `state_root` — корень сжатого разреженного дерева Меркла (compact Sparse Merkle Tree):
//! - ключ счёта `k = BLAKE3(адрес)`, лист `H(0x00 ‖ k ‖ balance ‖ nonce)`;
//! - пустое поддерево — 32 нулевых байта, поддерево из одного листа — сам лист;
//! - иначе `H(0x01 ‖ левое ‖ правое)` по очередному биту ключа.
//!
//! Корень зависит только от набора счетов, а не от порядка изменений. Для скорости
//! поддеревья первых `BUCKET_BITS` бит кешируются и пересчитываются только изменённые.
//! Итоговый корень: `H("nxc-state" ‖ корень счетов ‖ глобальные поля ‖ созревание ‖ реестр узлов)`;
//! реестр — `node_key ‖ запись ‖ ответил ли в эпохе` по порядку ключей (J-044).
//!
//! Изменения пишутся в журнал: `begin` → изменения → `commit` возвращает `Undo`,
//! по которому `revert` возвращает состояние назад (реорганизации, SPEC 4.4).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use nxc_crypto::{Hash, PublicKey, hash, hash_parts};

/// Кешируем поддеревья по первым 12 битам ключа: 4096 корзин.
const BUCKET_BITS: u32 = 12;
const BUCKETS: usize = 1 << BUCKET_BITS;
const EMPTY: Hash = [0; 32];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Account {
    /// Атомы, которые можно тратить (созревающие награды сюда не входят).
    pub balance: u64,
    /// Число отправленных транзакций; следующая должна иметь именно этот nonce.
    pub nonce: u64,
}

/// Глобальные поля состояния (SPEC 2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Globals {
    pub circulating: u64,
    pub node_pool: u64,
    /// Награда текущей эпохи награды (SPEC 3.5).
    pub epoch_reward: u64,
    /// Всего сожжено комиссий (для отчётов; на правила не влияет).
    pub burned_total: u64,
}

impl Globals {
    fn bytes(&self) -> [u8; 32] {
        let mut b = [0; 32];
        b[..8].copy_from_slice(&self.circulating.to_le_bytes());
        b[8..16].copy_from_slice(&self.node_pool.to_le_bytes());
        b[16..24].copy_from_slice(&self.epoch_reward.to_le_bytes());
        b[24..].copy_from_slice(&self.burned_total.to_le_bytes());
        b
    }
}

/// Зарегистрированный полный узел (SPEC 2.3, 4.2). Ключ в реестре — `node_key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeEntry {
    /// Кто внёс залог; ему залог и вернётся, только он может снять узел.
    pub owner: PublicKey,
    /// Куда идут выплаты узлу.
    pub payout: PublicKey,
    /// Залог, зафиксированный при регистрации; вернётся ровно он.
    pub bond: u64,
    /// Эпоха регистрации: выплаты — со следующей.
    pub registered_epoch: u64,
    /// Эпох подряд без ответа на проверку.
    pub missed: u64,
}

impl NodeEntry {
    fn bytes(&self) -> Vec<u8> {
        [&self.owner[..], &self.payout, &self.bond.to_le_bytes(), &self.registered_epoch.to_le_bytes(), &self.missed.to_le_bytes()].concat()
    }
}

/// Предложение рынка и сделка по нему (SPEC 4.5). Ключ — номер предложения.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub owner: PublicKey,
    /// 0 — продаю, 1 — куплю (для показа; правила одинаковые).
    pub kind: u8,
    /// Замороженные монеты владельца: в сделке можно передать не больше.
    pub amount: u64,
    /// Залог владельца и залог принявшего (одинаковые — по правилу в момент открытия).
    pub bond: u64,
    pub text: Vec<u8>,
    /// Кто принял; `None` — ещё никто.
    pub taker: Option<PublicKey>,
    /// Высота, после которой предложение или сделка закрываются сами.
    pub expires: u64,
    /// Сколько монет передать принявшему — голос владельца и голос принявшего.
    pub vote_owner: Option<u64>,
    pub vote_taker: Option<u64>,
}

impl Offer {
    /// Байты предложения (в снимке, в корне и в ответе узла кошельку).
    pub fn bytes(&self) -> Vec<u8> {
        let opt = |v: Option<u64>| v.map_or([0u8; 9], |x| {
            let mut b = [1u8; 9];
            b[1..].copy_from_slice(&x.to_le_bytes());
            b
        });
        let taker = self.taker.map_or([0u8; 33], |k| {
            let mut b = [1u8; 33];
            b[1..].copy_from_slice(&k);
            b
        });
        [
            &self.owner[..],
            &[self.kind],
            &self.amount.to_le_bytes(),
            &self.bond.to_le_bytes(),
            &(self.text.len() as u16).to_le_bytes(),
            &self.text,
            &taker,
            &self.expires.to_le_bytes(),
            &opt(self.vote_owner),
            &opt(self.vote_taker),
        ]
        .concat()
    }

    fn read(r: &mut Reader) -> Option<Self> {
        let (owner, kind, amount, bond) = (r.key()?, r.byte()?, r.u64()?, r.u64()?);
        let n = usize::from(u16::from_le_bytes([r.byte()?, r.byte()?]));
        let text = r.take(n)?.to_vec();
        let has = r.byte()? == 1;
        let k = r.key()?;
        let taker = has.then_some(k);
        let expires = r.u64()?;
        let mut vote = || -> Option<Option<u64>> {
            let on = r.byte()? == 1;
            let v = r.u64()?;
            Some(on.then_some(v))
        };
        let (vote_owner, vote_taker) = (vote()?, vote()?);
        Some(Self { owner, kind, amount, bond, text, taker, expires, vote_owner, vote_taker })
    }

    /// Предложение из байтов `bytes`; `None` — испорчено.
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let mut r = Reader(b);
        let o = Self::read(&mut r)?;
        r.0.is_empty().then_some(o)
    }
}

/// Сейф с меняющимся составом (SPEC 2.6). Ключ — адрес сейфа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vault {
    /// Правило подписей (`nxc_consensus::vault::Rule`): число и знаменатель доли (0 — просто число).
    pub rule: (u8, u8),
    /// Участников не больше; 0 — без ограничения (действует общий предел сети).
    pub max: u16,
    pub name: Vec<u8>,
    /// По возрастанию, без повторов.
    pub members: Vec<PublicKey>,
}

impl Vault {
    pub fn bytes(&self) -> Vec<u8> {
        let mut b = vec![self.rule.0, self.rule.1];
        b.extend_from_slice(&self.max.to_le_bytes());
        b.push(self.name.len() as u8);
        b.extend_from_slice(&self.name);
        b.extend_from_slice(&(self.members.len() as u16).to_le_bytes());
        b.extend(self.members.iter().flatten());
        b
    }

    fn read(r: &mut Reader) -> Option<Self> {
        let rule = (r.byte()?, r.byte()?);
        let max = u16::from_le_bytes([r.byte()?, r.byte()?]);
        let n = usize::from(r.byte()?);
        let name = r.take(n)?.to_vec();
        let n = u16::from_le_bytes([r.byte()?, r.byte()?]);
        let members = (0..n).map(|_| r.key()).collect::<Option<_>>()?;
        Some(Self { rule, max, name, members })
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let mut r = Reader(b);
        let v = Self::read(&mut r)?;
        r.0.is_empty().then_some(v)
    }

    pub fn has(&self, key: &PublicKey) -> bool {
        self.members.binary_search(key).is_ok()
    }
}

/// Замок на монеты (SPEC 2.7). Ключ — номер замка.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lock {
    /// Кто запер; ему монеты вернутся после срока.
    pub owner: PublicKey,
    /// Кто может забрать, если знает секрет.
    pub to: PublicKey,
    pub amount: u64,
    /// SHA-256 секрета.
    pub hash: Hash,
    /// Срок: unix-секунды по медианному времени цепи.
    pub until: u64,
}

impl Lock {
    pub fn bytes(&self) -> Vec<u8> {
        [&self.owner[..], &self.to, &self.amount.to_le_bytes(), &self.hash, &self.until.to_le_bytes()].concat()
    }

    fn read(r: &mut Reader) -> Option<Self> {
        Some(Self { owner: r.key()?, to: r.key()?, amount: r.u64()?, hash: r.key()?, until: r.u64()? })
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let mut r = Reader(b);
        let l = Self::read(&mut r)?;
        r.0.is_empty().then_some(l)
    }
}

/// Награда, которая станет доступна на высоте `unlock`.
pub type Maturing = Vec<(PublicKey, u64)>;

/// Всё, что нужно, чтобы отменить один блок.
#[derive(Debug, Clone, Default)]
pub struct Undo {
    accounts: Vec<(PublicKey, Option<Account>)>,
    globals: Option<Globals>,
    maturing: Vec<(u64, Option<Maturing>)>,
    nodes: Vec<(PublicKey, Option<NodeEntry>)>,
    proved: Vec<(PublicKey, bool)>,
    offers: Vec<(Hash, Option<Offer>)>,
    locks: Vec<(Hash, Option<Lock>)>,
    /// Каждый сейф — один раз за блок: запись бывает большой.
    vaults: HashMap<PublicKey, Option<Vault>>,
}

#[derive(Clone, Copy)]
struct Summary {
    count: u64,
    root: Hash,
}

const EMPTY_SUMMARY: Summary = Summary { count: 0, root: EMPTY };

fn combine(l: Summary, r: Summary) -> Summary {
    match (l.count, r.count) {
        (0, 0) => EMPTY_SUMMARY,
        (0, _) if r.count == 1 => r,
        (_, 0) if l.count == 1 => l,
        _ => Summary { count: l.count + r.count, root: hash_parts(&[&[1], &l.root, &r.root]) },
    }
}

fn bit(key: &Hash, depth: u32) -> bool {
    key[(depth / 8) as usize] & (0x80 >> (depth % 8)) != 0
}

/// Корень сжатого поддерева над отсортированными листами, начиная с бита `depth`.
fn subtree(leaves: &[(Hash, Hash)], depth: u32) -> Summary {
    match leaves.len() {
        0 => EMPTY_SUMMARY,
        1 => Summary { count: 1, root: leaves[0].1 },
        n => {
            let split = leaves.partition_point(|(k, _)| !bit(k, depth));
            let (l, r) = (subtree(&leaves[..split], depth + 1), subtree(&leaves[split..], depth + 1));
            Summary { count: n as u64, root: hash_parts(&[&[1], &l.root, &r.root]) }
        }
    }
}

pub fn account_key(address: &PublicKey) -> Hash {
    hash(address)
}

fn leaf_hash(key: &Hash, a: &Account) -> Hash {
    hash_parts(&[&[0], key, &a.balance.to_le_bytes(), &a.nonce.to_le_bytes()])
}

fn bucket_of(key: &Hash) -> usize {
    (usize::from(key[0]) << 4) | usize::from(key[1] >> 4)
}

#[derive(Clone)]
pub struct State {
    accounts: HashMap<PublicKey, Account>,
    /// Листья по корзинам: ключ → хеш листа (отсортированы по ключу).
    buckets: Vec<BTreeMap<Hash, Hash>>,
    cache: Vec<Option<Summary>>,
    pub globals: Globals,
    maturing: BTreeMap<u64, Maturing>,
    /// Реестр узлов: `node_key → запись`.
    nodes: BTreeMap<PublicKey, NodeEntry>,
    /// Узлы, ответившие на проверку в текущей эпохе.
    proved: BTreeSet<PublicKey>,
    /// Рынок: номер предложения → предложение (SPEC 4.5).
    offers: BTreeMap<Hash, Offer>,
    /// Сейфы (SPEC 2.6) и хеш каждой записи — чтобы не хешировать все составы на каждом блоке.
    vaults: BTreeMap<PublicKey, (Vault, Hash)>,
    /// Замки (SPEC 2.7): номер → запись.
    locks: BTreeMap<Hash, Lock>,
    journal: Option<Undo>,
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    pub fn new() -> Self {
        Self {
            accounts: HashMap::new(),
            buckets: vec![BTreeMap::new(); BUCKETS],
            cache: vec![None; BUCKETS],
            globals: Globals::default(),
            maturing: BTreeMap::new(),
            nodes: BTreeMap::new(),
            proved: BTreeSet::new(),
            offers: BTreeMap::new(),
            vaults: BTreeMap::new(),
            locks: BTreeMap::new(),
            journal: None,
        }
    }

    pub fn account(&self, address: &PublicKey) -> Account {
        self.accounts.get(address).copied().unwrap_or_default()
    }

    pub fn account_count(&self) -> usize {
        self.accounts.len()
    }

    pub fn set_account(&mut self, address: PublicKey, a: Account) {
        let prev = self.accounts.get(&address).copied();
        // Пишем каждое изменение: отмена идёт с конца, поэтому самое раннее значение
        // применяется последним — без поиска дублей.
        if let Some(j) = &mut self.journal {
            j.accounts.push((address, prev));
        }
        self.write_account(address, (a != Account::default()).then_some(a));
    }

    fn write_account(&mut self, address: PublicKey, a: Option<Account>) {
        let key = account_key(&address);
        let b = bucket_of(&key);
        match a {
            Some(a) => {
                self.accounts.insert(address, a);
                self.buckets[b].insert(key, leaf_hash(&key, &a));
            }
            None => {
                self.accounts.remove(&address);
                self.buckets[b].remove(&key);
            }
        }
        self.cache[b] = None;
    }

    pub fn set_globals(&mut self, g: Globals) {
        if let Some(j) = &mut self.journal
            && j.globals.is_none()
        {
            j.globals = Some(self.globals);
        }
        self.globals = g;
    }

    /// Начислить созревающую награду: станет доступна на высоте `unlock`.
    pub fn add_maturing(&mut self, unlock: u64, to: PublicKey, amount: u64) {
        if amount == 0 {
            return;
        }
        self.touch_maturing(unlock);
        self.maturing.entry(unlock).or_default().push((to, amount));
    }

    /// Забрать награды, созревшие к высоте `height` (включительно).
    pub fn take_matured(&mut self, height: u64) -> Maturing {
        let ready: Vec<u64> = self.maturing.range(..=height).map(|(h, _)| *h).collect();
        let mut out = Vec::new();
        for h in ready {
            self.touch_maturing(h);
            out.extend(self.maturing.remove(&h).unwrap_or_default());
        }
        out
    }

    /// Сколько ещё созревает на адрес (для кошелька и отчётов).
    pub fn maturing_for(&self, address: &PublicKey) -> u64 {
        self.maturing.values().flatten().filter(|(a, _)| a == address).map(|(_, v)| v).sum()
    }

    /// Высота, на которой созреет ближайшая награда адреса.
    pub fn next_unlock_for(&self, address: &PublicKey) -> Option<u64> {
        self.maturing.iter().find(|(_, v)| v.iter().any(|(a, _)| a == address)).map(|(h, _)| *h)
    }

    fn touch_maturing(&mut self, h: u64) {
        let prev = self.maturing.get(&h).cloned();
        if let Some(j) = &mut self.journal {
            j.maturing.push((h, prev));
        }
    }

    pub fn node(&self, node_key: &PublicKey) -> Option<NodeEntry> {
        self.nodes.get(node_key).copied()
    }

    /// Весь реестр по порядку ключей.
    pub fn nodes(&self) -> impl Iterator<Item = (&PublicKey, &NodeEntry)> {
        self.nodes.iter()
    }

    pub fn set_node(&mut self, node_key: PublicKey, e: Option<NodeEntry>) {
        let prev = self.nodes.get(&node_key).copied();
        if let Some(j) = &mut self.journal {
            j.nodes.push((node_key, prev));
        }
        match e {
            Some(e) => self.nodes.insert(node_key, e),
            None => self.nodes.remove(&node_key),
        };
    }

    pub fn is_proved(&self, node_key: &PublicKey) -> bool {
        self.proved.contains(node_key)
    }

    pub fn set_proved(&mut self, node_key: PublicKey, on: bool) {
        let prev = self.proved.contains(&node_key);
        if let Some(j) = &mut self.journal {
            j.proved.push((node_key, prev));
        }
        if on {
            self.proved.insert(node_key);
        } else {
            self.proved.remove(&node_key);
        }
    }

    /// Ответившие в эпохе (по порядку ключей).
    pub fn proved(&self) -> Vec<PublicKey> {
        self.proved.iter().copied().collect()
    }

    pub fn offer(&self, id: &Hash) -> Option<&Offer> {
        self.offers.get(id)
    }

    /// Все предложения по порядку номеров.
    pub fn offers(&self) -> impl Iterator<Item = (&Hash, &Offer)> {
        self.offers.iter()
    }

    pub fn set_offer(&mut self, id: Hash, o: Option<Offer>) {
        let prev = self.offers.get(&id).cloned();
        if let Some(j) = &mut self.journal {
            j.offers.push((id, prev));
        }
        match o {
            Some(o) => self.offers.insert(id, o),
            None => self.offers.remove(&id),
        };
    }

    pub fn vault(&self, address: &PublicKey) -> Option<&Vault> {
        self.vaults.get(address).map(|v| &v.0)
    }

    pub fn vaults(&self) -> impl Iterator<Item = (&PublicKey, &Vault)> {
        self.vaults.iter().map(|(k, v)| (k, &v.0))
    }

    pub fn set_vault(&mut self, address: PublicKey, v: Vault) {
        if let Some(j) = &mut self.journal {
            j.vaults.entry(address).or_insert_with(|| self.vaults.get(&address).map(|v| v.0.clone()));
        }
        let h = hash(&v.bytes());
        self.vaults.insert(address, (v, h));
    }

    pub fn lock(&self, id: &Hash) -> Option<&Lock> {
        self.locks.get(id)
    }

    pub fn locks(&self) -> impl Iterator<Item = (&Hash, &Lock)> {
        self.locks.iter()
    }

    pub fn set_lock(&mut self, id: Hash, l: Option<Lock>) {
        let prev = match l {
            Some(l) => self.locks.insert(id, l),
            None => self.locks.remove(&id),
        };
        if let Some(j) = &mut self.journal {
            j.locks.push((id, prev));
        }
    }

    /// Начать запись изменений одного блока.
    pub fn begin(&mut self) {
        self.journal = Some(Undo::default());
    }

    /// Закончить запись: вернуть то, что нужно для отмены блока.
    pub fn commit(&mut self) -> Undo {
        self.journal.take().unwrap_or_default()
    }

    /// Отменить блок (или незаконченный блок, если запись ещё идёт).
    pub fn revert(&mut self, undo: Undo) {
        self.journal = None;
        for (address, prev) in undo.accounts.into_iter().rev() {
            self.write_account(address, prev);
        }
        if let Some(g) = undo.globals {
            self.globals = g;
        }
        for (h, prev) in undo.maturing.into_iter().rev() {
            match prev {
                Some(v) => self.maturing.insert(h, v),
                None => self.maturing.remove(&h),
            };
        }
        for (k, prev) in undo.nodes.into_iter().rev() {
            match prev {
                Some(e) => self.nodes.insert(k, e),
                None => self.nodes.remove(&k),
            };
        }
        for (k, prev) in undo.proved.into_iter().rev() {
            if prev {
                self.proved.insert(k);
            } else {
                self.proved.remove(&k);
            }
        }
        for (k, prev) in undo.offers.into_iter().rev() {
            match prev {
                Some(o) => self.offers.insert(k, o),
                None => self.offers.remove(&k),
            };
        }
        for (k, prev) in undo.locks.into_iter().rev() {
            self.set_lock(k, prev);
        }
        for (k, prev) in undo.vaults {
            match prev {
                Some(v) => self.set_vault(k, v),
                None => {
                    self.vaults.remove(&k);
                }
            }
        }
    }


    /// Байты состояния для снимка на диске (J-052): счета по порядку ключей, глобальные поля,
    /// созревающие награды, реестр узлов, ответившие. Все числа little-endian.
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::with_capacity(16 + self.accounts.len() * 48);
        o.extend_from_slice(b"NXCS4");
        let mut acc: Vec<_> = self.accounts.iter().collect();
        acc.sort_unstable_by_key(|(k, _)| **k);
        o.extend_from_slice(&(acc.len() as u64).to_le_bytes());
        for (k, a) in acc {
            o.extend_from_slice(k);
            o.extend_from_slice(&a.balance.to_le_bytes());
            o.extend_from_slice(&a.nonce.to_le_bytes());
        }
        o.extend_from_slice(&self.globals.bytes());
        o.extend_from_slice(&(self.maturing.len() as u64).to_le_bytes());
        for (h, list) in &self.maturing {
            o.extend_from_slice(&h.to_le_bytes());
            o.extend_from_slice(&(list.len() as u64).to_le_bytes());
            for (k, v) in list {
                o.extend_from_slice(k);
                o.extend_from_slice(&v.to_le_bytes());
            }
        }
        o.extend_from_slice(&(self.nodes.len() as u64).to_le_bytes());
        for (k, e) in &self.nodes {
            o.extend_from_slice(k);
            o.extend_from_slice(&e.bytes());
        }
        o.extend_from_slice(&(self.proved.len() as u64).to_le_bytes());
        for k in &self.proved {
            o.extend_from_slice(k);
        }
        o.extend_from_slice(&(self.offers.len() as u64).to_le_bytes());
        for (k, of) in &self.offers {
            o.extend_from_slice(k);
            o.extend_from_slice(&of.bytes());
        }
        o.extend_from_slice(&(self.vaults.len() as u64).to_le_bytes());
        for (k, (v, _)) in &self.vaults {
            o.extend_from_slice(k);
            o.extend_from_slice(&v.bytes());
        }
        o.extend_from_slice(&(self.locks.len() as u64).to_le_bytes());
        for (k, l) in &self.locks {
            o.extend_from_slice(k);
            o.extend_from_slice(&l.bytes());
        }
        o
    }

    /// Состояние из байтов `encode`; `None` — файл испорчен.
    pub fn decode(b: &[u8]) -> Option<Self> {
        // NXCS1 — снимки до рынка (J-083): без предложений; NXCS2 — до сейфов (J-134); NXCS3 — до замков (J-137).
        let (version, rest) = match b.split_at_checked(5)? {
            (b"NXCS4", r) => (4, r),
            (b"NXCS3", r) => (3, r),
            (b"NXCS2", r) => (2, r),
            (b"NXCS1", r) => (1, r),
            _ => return None,
        };
        let mut r = Reader(rest);
        let mut s = Self::new();
        for _ in 0..r.u64()? {
            let k = r.key()?;
            let a = Account { balance: r.u64()?, nonce: r.u64()? };
            s.write_account(k, Some(a));
        }
        s.globals = Globals { circulating: r.u64()?, node_pool: r.u64()?, epoch_reward: r.u64()?, burned_total: r.u64()? };
        for _ in 0..r.u64()? {
            let h = r.u64()?;
            let n = r.u64()?;
            let mut list = Vec::new();
            for _ in 0..n {
                list.push((r.key()?, r.u64()?));
            }
            s.maturing.insert(h, list);
        }
        for _ in 0..r.u64()? {
            let k = r.key()?;
            let e = NodeEntry { owner: r.key()?, payout: r.key()?, bond: r.u64()?, registered_epoch: r.u64()?, missed: r.u64()? };
            s.nodes.insert(k, e);
        }
        for _ in 0..r.u64()? {
            s.proved.insert(r.key()?);
        }
        if version >= 2 {
            for _ in 0..r.u64()? {
                let id = r.key()?;
                let o = Offer::read(&mut r)?;
                s.offers.insert(id, o);
            }
        }
        if version >= 3 {
            for _ in 0..r.u64()? {
                let k = r.key()?;
                let v = Vault::read(&mut r)?;
                s.set_vault(k, v);
            }
        }
        if version >= 4 {
            for _ in 0..r.u64()? {
                let k = r.key()?;
                let l = Lock::read(&mut r)?;
                s.locks.insert(k, l);
            }
        }
        r.0.is_empty().then_some(s)
    }

    /// Отменить незаконченный блок (блок оказался невалидным посреди применения).
    pub fn abort(&mut self) {
        if let Some(undo) = self.journal.take() {
            self.revert(undo);
        }
    }

    /// Корень дерева счетов.
    pub fn accounts_root(&mut self) -> Hash {
        let mut level: Vec<Summary> = (0..BUCKETS)
            .map(|b| {
                *self.cache[b].get_or_insert_with(|| {
                    let leaves: Vec<(Hash, Hash)> = self.buckets[b].iter().map(|(k, v)| (*k, *v)).collect();
                    subtree(&leaves, BUCKET_BITS)
                })
            })
            .collect();
        while level.len() > 1 {
            level = level.chunks(2).map(|p| combine(p[0], p[1])).collect();
        }
        level[0].root
    }

    /// `state_root` для заголовка блока.
    pub fn root(&mut self) -> Hash {
        let accounts = self.accounts_root();
        let mut m = Vec::new();
        for (h, list) in &self.maturing {
            m.extend_from_slice(&h.to_le_bytes());
            for (a, v) in list {
                m.extend_from_slice(a);
                m.extend_from_slice(&v.to_le_bytes());
            }
        }
        let mut n = Vec::new();
        for (k, e) in &self.nodes {
            n.extend_from_slice(k);
            n.extend_from_slice(&e.bytes());
            n.push(u8::from(self.proved.contains(k)));
        }
        let mut base = self.root_without_vaults(&accounts, &m, &n);
        // Замки, как и сейфы, входят в корень, только когда они есть (J-137).
        if !self.locks.is_empty() {
            let list: Vec<u8> = self.locks.iter().flat_map(|(k, l)| [k.to_vec(), l.bytes()]).flatten().collect();
            base = hash_parts(&[b"nxc-locks", &base, &hash(&list)]);
        }
        if self.vaults.is_empty() {
            return base;
        }
        // Сейфы входят в корень, только когда они есть: старые блоки не меняются (J-134).
        let list: Vec<u8> = self.vaults.iter().flat_map(|(k, (_, h))| [*k, *h]).flatten().collect();
        hash_parts(&[b"nxc-vaults", &base, &hash(&list)])
    }

    fn root_without_vaults(&self, accounts: &Hash, m: &[u8], n: &[u8]) -> Hash {
        if self.offers.is_empty() {
            return hash_parts(&[b"nxc-state", accounts, &self.globals.bytes(), &hash(m), &hash(n)]);
        }
        // Рынок входит в корень, только когда есть предложения: старые блоки не меняются (J-083).
        let mut o = Vec::new();
        for (k, of) in &self.offers {
            o.extend_from_slice(k);
            o.extend_from_slice(&of.bytes());
        }
        hash_parts(&[b"nxc-state", accounts, &self.globals.bytes(), &hash(m), &hash(n), &hash(&o)])
    }
}

/// Корень по полному пересчёту без кеша — для проверки кеша в тестах.
pub fn accounts_root_reference(accounts: &[(PublicKey, Account)]) -> Hash {
    let mut leaves: Vec<(Hash, Hash)> = accounts
        .iter()
        .filter(|(_, a)| *a != Account::default())
        .map(|(addr, a)| {
            let k = account_key(addr);
            (k, leaf_hash(&k, a))
        })
        .collect();
    leaves.sort_unstable();
    subtree(&leaves, 0).root
}

/// Чтение снимка по порядку.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn key(&mut self) -> Option<PublicKey> {
        self.take(32)?.try_into().ok()
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vaults_in_root_snapshot_and_undo() {
        let v = |n: u8| Vault { rule: (1, 2), max: 9, name: "Банка".into(), members: (1..=n).map(|i| [i; 32]).collect() };
        let mut s = State::new();
        let empty = s.root();
        s.begin();
        s.set_vault([7; 32], v(1));
        s.set_vault([7; 32], v(2));
        let first = s.commit();
        let two = s.root();
        assert_ne!(two, empty);
        let mut copy = State::decode(&s.encode()).unwrap();
        assert_eq!((copy.root(), copy.vault(&[7; 32])), (two, Some(&v(2))));
        s.begin();
        s.set_vault([7; 32], v(3));
        s.set_vault([7; 32], v(4));
        let second = s.commit();
        assert_ne!(s.root(), two);
        s.revert(second);
        assert_eq!(s.root(), two);
        s.revert(first);
        assert_eq!(s.root(), empty);
        assert!(v(3).has(&[2; 32]) && !v(3).has(&[4; 32]));
        // Снимок прошлой версии (без сейфов) по-прежнему читается.
        let mut old = s.encode();
        old.truncate(old.len() - 16);
        old[4] = b'2';
        assert!(State::decode(&old).is_some());
    }

    #[test]
    fn locks_in_root_snapshot_and_undo() {
        let l = |amount| Lock { owner: [1; 32], to: [2; 32], amount, hash: [3; 32], until: 9 };
        let mut s = State::new();
        let empty = s.root();
        s.begin();
        s.set_lock([7; 32], Some(l(1)));
        let first = s.commit();
        let one = s.root();
        assert_ne!(one, empty);
        let mut copy = State::decode(&s.encode()).unwrap();
        assert_eq!((copy.root(), copy.lock(&[7; 32])), (one, Some(&l(1))));
        s.begin();
        s.set_lock([7; 32], None);
        s.set_lock([8; 32], Some(l(2)));
        s.set_lock([8; 32], None);
        let second = s.commit();
        assert_eq!(s.root(), empty);
        s.revert(second);
        assert_eq!(s.root(), one);
        s.revert(first);
        assert_eq!(s.root(), empty);
        assert_eq!(Lock::from_bytes(&l(5).bytes()), Some(l(5)));
        // Снимок без замков (NXCS3) читается.
        let mut old = s.encode();
        old.truncate(old.len() - 8);
        old[4] = b'3';
        assert!(State::decode(&old).is_some());
    }

    fn addr(i: u64) -> PublicKey {
        hash(&i.to_le_bytes())
    }

    #[test]
    fn snapshot_bytes_roundtrip_keeps_root() {
        let mut s = State::new();
        for i in 0..300 {
            s.set_account(addr(i), Account { balance: i + 1, nonce: i % 3 });
        }
        s.set_globals(Globals { circulating: 9, node_pool: 8, epoch_reward: 7, burned_total: 6 });
        s.add_maturing(100, addr(1), 5);
        s.add_maturing(100, addr(2), 6);
        s.set_node(addr(3), Some(NodeEntry { owner: addr(4), payout: addr(5), bond: 10, registered_epoch: 1, missed: 2 }));
        s.set_proved(addr(3), true);
        let before = s.root();
        s.set_offer(addr(9), Some(Offer { owner: addr(1), kind: 1, amount: 5, bond: 2, text: b"hi".to_vec(), taker: Some(addr(2)), expires: 77, vote_owner: Some(3), vote_taker: None }));
        assert_ne!(s.root(), before, "предложение входит в корень");
        let b = s.encode();
        let mut t = State::decode(&b).unwrap();
        assert_eq!(t.root(), s.root());
        assert_eq!(t.encode(), b);
        assert!(State::decode(&b[..b.len() - 1]).is_none(), "обрезанный снимок не принимается");
        s.begin();
        s.set_offer(addr(9), None);
        let u = s.commit();
        assert_eq!(s.root(), before, "без предложений корень прежний — старые блоки не меняются");
        s.revert(u);
        assert_eq!(s.offer(&addr(9)).map(|o| o.amount), Some(5));
    }

    #[test]
    fn empty_and_single() {
        let mut s = State::new();
        assert_eq!(s.accounts_root(), EMPTY);
        let a = Account { balance: 5, nonce: 1 };
        s.set_account(addr(1), a);
        let k = account_key(&addr(1));
        assert_eq!(s.accounts_root(), leaf_hash(&k, &a), "одно поддерево из одного листа — сам лист");
    }

    #[test]
    fn cached_root_equals_full_recomputation() {
        let mut s = State::new();
        let mut all = Vec::new();
        for i in 0..3_000u64 {
            let a = Account { balance: i * 7 + 1, nonce: i % 5 };
            s.set_account(addr(i), a);
            all.push((addr(i), a));
            if i % 997 == 0 {
                assert_eq!(s.accounts_root(), accounts_root_reference(&all));
            }
        }
        assert_eq!(s.accounts_root(), accounts_root_reference(&all));
    }

    #[test]
    fn root_does_not_depend_on_order() {
        let (mut a, mut b) = (State::new(), State::new());
        for i in 0..500 {
            a.set_account(addr(i), Account { balance: i + 1, nonce: 0 });
        }
        for i in (0..500).rev() {
            b.set_account(addr(i), Account { balance: i + 1, nonce: 0 });
        }
        assert_eq!(a.root(), b.root());
    }

    #[test]
    fn revert_restores_everything() {
        let mut s = State::new();
        s.set_account(addr(1), Account { balance: 10, nonce: 0 });
        s.add_maturing(100, addr(1), 5);
        let before = s.root();

        s.begin();
        s.set_account(addr(1), Account { balance: 3, nonce: 1 });
        s.set_account(addr(1), Account { balance: 2, nonce: 2 });
        s.set_account(addr(2), Account { balance: 8, nonce: 0 });
        s.set_globals(Globals { circulating: 99, ..s.globals });
        s.add_maturing(200, addr(2), 1);
        assert_eq!(s.take_matured(150), vec![(addr(1), 5)]);
        let undo = s.commit();
        assert_ne!(s.root(), before);

        s.revert(undo);
        assert_eq!(s.root(), before);
        assert_eq!(s.account(&addr(2)), Account::default());
        assert_eq!(s.maturing_for(&addr(1)), 5);
    }

    #[test]
    fn abort_drops_half_applied_block() {
        let mut s = State::new();
        s.set_account(addr(1), Account { balance: 10, nonce: 0 });
        let before = s.root();
        s.begin();
        s.set_account(addr(1), Account { balance: 0, nonce: 1 });
        s.abort();
        assert_eq!(s.root(), before);
    }
}
