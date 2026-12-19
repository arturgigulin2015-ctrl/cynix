//! Ядро кошелька Cynix (SPEC 1, 10; J-043). Приложение и командная строка только вызывают его.
//!
//! - `Wallet`: слова BIP39 → ключ SLIP-0010 по пути `m/44'/coin_type'/account'/0'/index'` → адрес.
//!   Ключ живёт только в памяти кошелька, наружу уходят адрес и подписанные переводы.
//! - `NodeClient`: связь с узлом по TCP (или через Tor): баланс, nonce, подсказка комиссии,
//!   отправка перевода с ответом «принят» / причина отказа.

pub mod keystore;
pub mod registry;
pub mod sync;
pub mod chat;

use std::io::BufReader;
use std::net::TcpStream;
use std::time::Duration;

use nxc_chain::{NodeOp, NodeTx, Transfer, Tx};
use nxc_consensus::fee::min_fee_for_size;
use nxc_consensus::Params;
use nxc_crypto::wallet_keys::{MnemonicError, address, mnemonic_to_seed, slip10_ed25519};
use nxc_crypto::{Keypair, PublicKey};
use nxc_p2p::proto::{Msg, socks5_connect};

pub struct Wallet {
    key: Keypair,
    pub public: PublicKey,
    pub address: String,
}

/// Слова из файла кошелька: зашифрованный — пароль из `NXC_WALLET_PASSWORD` или с клавиатуры;
/// старый открытый файл читается как есть (только тестовые сети — проверяет вызывающий).
/// Возвращает (слова, был ли файл зашифрован).
pub fn read_words(path: &str) -> Result<(String, bool), String> {
    let data = std::fs::read(path).map_err(|e| format!("не прочитать {path}: {e}"))?;
    if !keystore::is_encrypted(&data) {
        return Ok((String::from_utf8_lossy(&data).trim().to_string(), false));
    }
    let password = match std::env::var("NXC_WALLET_PASSWORD") {
        Ok(p) => p,
        Err(_) => rpassword::prompt_password(format!("Пароль кошелька {path}: ")).map_err(|e| format!("не прочитать пароль: {e}"))?,
    };
    keystore::decrypt(&data, &password).map(|w| (w, true)).map_err(|_| "неверный пароль или файл испорчен".into())
}

/// Найти работу лёгкого блока (BLAKE3 заголовка ≤ target лёгкой сложности) на всех ядрах.
/// `stop` — прервать.
pub fn mine_light(p: &Params, b: nxc_chain::Block, stop: impl Fn() -> bool + Sync) -> Option<nxc_chain::Block> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let target = nxc_consensus::chainwork::target_from_difficulty(p.light_difficulty);
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get) as u64;
    let done = AtomicBool::new(false);
    let found = std::sync::Mutex::new(None);
    std::thread::scope(|s| {
        for t in 0..threads {
            let (mut h, done, found, stop) = (b.header, &done, &found, &stop);
            h.nonce = t;
            s.spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    for _ in 0..50_000 {
                        if h.hash() <= target {
                            *found.lock().expect("находка") = Some(h);
                            done.store(true, Ordering::Relaxed);
                            return;
                        }
                        h.nonce = h.nonce.wrapping_add(threads);
                    }
                    if stop() {
                        done.store(true, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    let h = found.into_inner().expect("находка")?;
    Some(nxc_chain::Block { header: h, txs: b.txs })
}

impl Wallet {
    /// Кошелёк из слов (и необязательного пароля к словам), счёт `account`, адрес номер `index`.
    pub fn from_words(p: &Params, words: &str, passphrase: &str, account: u32, index: u32) -> Result<Self, MnemonicError> {
        let seed = mnemonic_to_seed(words, passphrase)?;
        let (secret, _) = slip10_ed25519(&seed, &[44, p.wallet_coin_type, account, 0, index]);
        let key = Keypair::from_secret(&secret);
        let public = key.public();
        Ok(Self { key, public, address: address(&public) })
    }

    /// Ключ (для узла: его ключ `node_key` — это кошелёк из своих слов).
    pub const fn keypair(&self) -> &Keypair {
        &self.key
    }

    /// Подписанная транзакция узла (регистрация, выход). Комиссия — минимальная за размер.
    pub fn node_tx(&self, p: &Params, op: NodeOp, nonce: u64) -> NodeTx {
        let size = NodeTx::signed(&self.key, p.chain_id, nonce, 0, op.clone()).size();
        NodeTx::signed(&self.key, p.chain_id, nonce, min_fee_for_size(p, size), op)
    }

    /// Подписанный перевод.
    pub fn transfer(&self, p: &Params, to: PublicKey, amount: u64, fee: u64, nonce: u64) -> Transfer {
        Transfer::signed(&self.key, p.chain_id, nonce, fee, to, amount, vec![])
    }
}

/// Что узел знает о счёте.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountInfo {
    pub balance: u64,
    /// Номер следующего перевода (с учётом ещё не попавших в блок).
    pub nonce: u64,
    /// Комиссия, с которой перевод попадёт в ближайшие блоки.
    pub fee: u64,
    pub height: u64,
    /// Награды майнера, которые ещё созревают (SPEC 3.5, `coinbase_maturity`).
    pub maturing: u64,
    /// Высота, на которой созреет ближайшая награда; 0 — созревающих нет.
    pub unlock: u64,
    /// Комиссия быстрого перевода (лёгкий блок); 0 — в этой сети лёгких блоков нет.
    pub light_fee: u64,
    /// Сколько транзакций счёта уже записано в блоки (следующая неподтверждённая — с этим nonce).
    pub confirmed: u64,
}

pub struct NodeClient {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    max_frame: u32,
}

impl NodeClient {
    /// `socks` — адрес Tor (127.0.0.1:9050), если узел — `.onion` или нужна анонимность.
    pub fn connect(p: &Params, node: &str, socks: Option<&str>) -> std::io::Result<Self> {
        let s = match socks {
            Some(proxy) => {
                let (host, port) = node.rsplit_once(':').ok_or_else(|| std::io::Error::other("адрес без порта"))?;
                socks5_connect(proxy, host, port.parse().map_err(|_| std::io::Error::other("плохой порт"))?)?
            }
            None => TcpStream::connect(node)?,
        };
        s.set_read_timeout(Some(Duration::from_secs(30)))?;
        Ok(Self { writer: s.try_clone()?, reader: BufReader::new(s), max_frame: p.max_block_bytes as u32 + 1_024 })
    }

    /// Ждать ответа нужного вида; остальные сообщения узла (приветствие, блоки) пропускаем.
    fn ask<T>(&mut self, m: &Msg, pick: impl Fn(Msg) -> Option<T>) -> std::io::Result<T> {
        m.write(&mut self.writer)?;
        loop {
            if let Some(x) = pick(Msg::read(&mut self.reader, self.max_frame)?) {
                return Ok(x);
            }
        }
    }

    /// Положить зашифрованную записку в ящик синхронизации на узле (J-079).
    pub fn sync_put(&mut self, mailbox: [u8; 32], data: Vec<u8>) -> std::io::Result<()> {
        Msg::SyncPut { mailbox, data }.write(&mut self.writer)
    }

    /// Записки ящика и наш адрес, каким его видит узел.
    pub fn sync_get(&mut self, mailbox: [u8; 32]) -> std::io::Result<(String, Vec<Vec<u8>>)> {
        self.ask(&Msg::SyncGet { mailbox }, |m| match m {
            Msg::SyncBox { you, items } => Some((you, items)),
            _ => None,
        })
    }

    /// Все предложения и сделки рынка (SPEC 4.5): (номер, предложение).
    pub fn offers(&mut self) -> std::io::Result<Vec<([u8; 32], nxc_state::Offer)>> {
        let items = self.ask(&Msg::GetOffers, |m| match m {
            Msg::Offers(v) => Some(v),
            _ => None,
        })?;
        Ok(items
            .iter()
            .filter_map(|b| Some((b.get(..32)?.try_into().ok()?, nxc_state::Offer::from_bytes(&b[32..])?)))
            .collect())
    }

    pub fn account(&mut self, key: &PublicKey, amount: u64) -> std::io::Result<AccountInfo> {
        self.ask(&Msg::GetAccount { key: *key, amount }, |m| match m {
            Msg::Account { balance, nonce, fee, height, maturing, unlock, light_fee, confirmed } => Some(AccountInfo { balance, nonce, fee, height, maturing, unlock, light_fee, confirmed }),
            _ => None,
        })
    }

    /// Заготовка лёгкого блока (SPEC 3.7, проект): `None` — переводов для лёгкого блока у узла нет.
    pub fn light_template(&mut self, p: &Params) -> std::io::Result<Option<nxc_chain::Block>> {
        let bytes = self.ask(&Msg::GetTemplate { miner: [0; 32], algo: nxc_chain::LIGHT_ALGO }, |m| match m {
            Msg::Template { block, .. } => Some(block),
            _ => None,
        })?;
        if bytes.is_empty() {
            return Ok(None);
        }
        nxc_chain::Block::decode(&bytes, p.max_block_bytes as usize, p.max_memo_bytes as usize).map(Some).map_err(|e| std::io::Error::other(format!("плохая заготовка: {e:?}")))
    }

    /// Обычная заготовка блока на вершине (для спам-теста: из неё строится пустой лёгкий блок).
    pub fn normal_template(&mut self, p: &Params) -> std::io::Result<nxc_chain::Block> {
        let bytes = self.ask(&Msg::GetTemplate { miner: [0; 32], algo: 255 }, |m| match m {
            Msg::Template { block, .. } => Some(block),
            _ => None,
        })?;
        nxc_chain::Block::decode(&bytes, p.max_block_bytes as usize, p.max_memo_bytes as usize).map_err(|e| std::io::Error::other(format!("плохая заготовка: {e:?}")))
    }

    /// Отправить блок узлу (ответа нет — узел проверит и разошлёт).
    pub fn submit_block(&mut self, b: &nxc_chain::Block) -> std::io::Result<()> {
        Msg::Block(b.encode()).write(&mut self.writer)
    }

    /// Отправить перевод. `Ok(Err(причина))` — узел отказал (мало денег, низкая комиссия…).
    pub fn send(&mut self, t: impl Into<Tx>) -> std::io::Result<Result<(), String>> {
        self.ask(&Msg::Tx(t.into().encode()), |m| match m {
            Msg::TxReply(r) => Some(if r.is_empty() { Ok(()) } else { Err(r) }),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_consensus::params::{MAINNET, TESTNET};

    const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn same_words_same_address_and_networks_differ() {
        let a = Wallet::from_words(&TESTNET, WORDS, "", 0, 0).unwrap();
        let b = Wallet::from_words(&TESTNET, WORDS, "", 0, 0).unwrap();
        assert_eq!(a.address, b.address);
        assert_eq!(a.address.len(), 60);
        assert_ne!(a.address, Wallet::from_words(&TESTNET, WORDS, "", 0, 1).unwrap().address, "другой индекс — другой адрес");
        assert_ne!(a.address, Wallet::from_words(&TESTNET, WORDS, "пароль", 0, 0).unwrap().address, "пароль к словам меняет ключ");
        assert_ne!(a.address, Wallet::from_words(&MAINNET, WORDS, "", 0, 0).unwrap().address, "тестовые монеты на другом адресе");
    }

    /// Слова тестового кошелька testnet (J-054) дают ключ из параметров, и в genesis на нём монеты.
    #[test]
    fn testnet_faucet_words_match_genesis_funds() {
        let w = Wallet::from_words(&TESTNET, "praise slab banana soft join switch sentence price soap try ice will", "", 0, 0).unwrap();
        assert_eq!(w.public, nxc_consensus::params::TESTNET_FAUCET);
        let c = nxc_chain::Chain::new(TESTNET.clone(), 0);
        assert_eq!(c.state.account(&w.public).balance, 10_000 * nxc_consensus::amount::COIN);
        assert_eq!(c.state.globals.circulating, 10_000 * nxc_consensus::amount::COIN);
        assert!(nxc_consensus::params::MAINNET.genesis_funds.is_empty(), "в mainnet монет в genesis нет");
    }

    #[test]
    fn transfer_is_signed_by_wallet_key() {
        let w = Wallet::from_words(&TESTNET, WORDS, "", 0, 0).unwrap();
        let t = w.transfer(&TESTNET, [5; 32], 100, 10, 0);
        assert_eq!(t.from, w.public);
        assert!(t.signature_ok());
    }
}
