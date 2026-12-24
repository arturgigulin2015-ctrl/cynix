//! Ядро майнинга Cynix (SPEC 3.2, J-041): работа майнера.
//!
//! **RandomX** (процессор) — официальная библиотека на C++ через обёртку `randomx-rs`.
//! Вход — все байты заголовка вместе с `nonce`; `pow_extra` у блоков RandomX нулевой (иначе
//! один и тот же труд давал бы разные блоки). Ключ (seed) — хеш блока, который меняется
//! каждые `rx_seed_interval` блоков с отставанием `rx_seed_lag` (как в Monero), считает цепь.
//! Блок верен, если хеш как 256-битное число (старший байт первый) ≤ `target_rx`.
//!
//! Объекты библиотеки нельзя передавать между потоками, поэтому RandomX живёт в своём потоке,
//! а `RandomX` — лёгкая ручка, через которую ему шлют задания. Режим «лёгкий» (256 МБ):
//! хватает для проверки и майнинга в тестовой сети; быстрый режим (2 ГБ) — для майнера позже.
//!
//! **KawPoW** (видеокарта) — свой код на чистом Rust (`kawpow`, J-042), сверен с контрольными
//! примерами Ravencoin. Вход — BLAKE3 заголовка с нулевыми `nonce` и `pow_extra`, плюс `nonce`
//! и высота; `pow_extra` — mix_hash. Блок верен, если итоговый хеш ≤ `target_kp` и mix совпал.
//! Сначала дёшево (один Keccak) считается итог по присланному mix — подделка отсекается без DAG.

pub mod kawpow;

#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use nxc_chain::Header;
#[cfg(not(target_arch = "wasm32"))]
use nxc_chain::Pow;
use nxc_crypto::{Hash, hash};
#[cfg(not(target_arch = "wasm32"))]
use randomx_rs::{RandomXCache, RandomXFlag, RandomXVM};

/// Хеш подходит: как число (старший байт первый) не больше target.
pub fn meets_target(hash: &Hash, target: &[u8; 32]) -> bool {
    hash <= target
}

#[cfg(not(target_arch = "wasm32"))]
struct Job {
    key: Vec<u8>,
    inputs: Vec<Vec<u8>>,
    reply: mpsc::Sender<Vec<Hash>>,
}

/// В браузере (wasm32) RandomX нет: библиотека на C++ (J-142); там только KawPoW.
/// Ручка RandomX: клонируется и передаётся между потоками; сама библиотека — в своём потоке.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct RandomX {
    jobs: mpsc::Sender<Job>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for RandomX {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl RandomX {
    pub fn new() -> Self {
        let (jobs, rx) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            let flags = RandomXFlag::get_recommended_flags();
            let mut vm: Option<(Vec<u8>, RandomXVM)> = None;
            for job in rx {
                if vm.as_ref().is_none_or(|(k, _)| *k != job.key) {
                    // Смена ключа — раз в 2048 блоков: новый кэш 256 МБ (~0.5 с).
                    let cache = RandomXCache::new(flags, &job.key).expect("кэш RandomX");
                    vm = Some((job.key, RandomXVM::new(flags, Some(cache), None).expect("машина RandomX")));
                }
                let (_, m) = vm.as_ref().expect("машина создана выше");
                let hashes = job
                    .inputs
                    .iter()
                    .map(|i| m.calculate_hash(i).expect("хеш RandomX").try_into().expect("32 байта"))
                    .collect();
                let _ = job.reply.send(hashes);
            }
        });
        Self { jobs }
    }

    /// Хеши RandomX нескольких входов с одним ключом (одно задание — меньше пересылок).
    pub fn hash_many(&self, key: &[u8], inputs: Vec<Vec<u8>>) -> Vec<Hash> {
        let (reply, answer) = mpsc::channel();
        self.jobs.send(Job { key: key.to_vec(), inputs, reply }).expect("поток RandomX");
        answer.recv().expect("поток RandomX")
    }

    pub fn hash(&self, key: &[u8], input: &[u8]) -> Hash {
        self.hash_many(key, vec![input.to_vec()])[0]
    }

    /// Перебрать `tries` значений `nonce`, начиная с `h.nonce`. Нашли — заголовок с этим nonce.
    pub fn mine(&self, h: &Header, seed: &Hash, tries: u64) -> Option<Header> {
        let headers: Vec<Header> = (0..tries).map(|i| Header { nonce: h.nonce.wrapping_add(i), pow_extra: [0; 32], ..*h }).collect();
        let hashes = self.hash_many(seed, headers.iter().map(|x| x.encode().to_vec()).collect());
        headers.into_iter().zip(hashes).find(|(x, hash)| meets_target(hash, &x.target_rx)).map(|(x, _)| x)
    }
}

/// KawPoW: кэш текущей эпохи (меняется раз в 7500 блоков, строится ~0.5 с).
#[derive(Clone, Default)]
pub struct KawPow {
    epoch: Arc<Mutex<Option<Arc<kawpow::Epoch>>>>,
}

impl KawPow {
    pub fn epoch(&self, height: u64) -> Arc<kawpow::Epoch> {
        let n = kawpow::epoch_of(height);
        let mut e = self.epoch.lock().expect("эпоха KawPoW");
        match e.as_ref() {
            Some(x) if x.number == n => x.clone(),
            _ => {
                let x = Arc::new(kawpow::Epoch::new(n));
                *e = Some(x.clone());
                x
            }
        }
    }

    /// Вход KawPoW: BLAKE3 заголовка без `nonce` и `pow_extra`.
    pub fn header_hash(h: &Header) -> Hash {
        hash(&Header { nonce: 0, pow_extra: [0; 32], ..*h }.encode())
    }

    pub fn check(&self, h: &Header) -> bool {
        let hh = Self::header_hash(h);
        // Дёшево: итог по присланному mix. Не прошёл — DAG не трогаем.
        if !meets_target(&kawpow::final_from_mix(&hh, h.nonce, &h.pow_extra), &h.target_kp) {
            return false;
        }
        kawpow::hash(&self.epoch(h.height), h.height, &hh, h.nonce).0 == h.pow_extra
    }

    /// Перебрать `tries` значений `nonce` на процессоре (медленно; для тестовой сети).
    pub fn mine(&self, h: &Header, tries: u64) -> Option<Header> {
        let (e, hh) = (self.epoch(h.height), Self::header_hash(h));
        (0..tries).map(|i| h.nonce.wrapping_add(i)).find_map(|nonce| {
            let (mix, fin) = kawpow::hash(&e, h.height, &hh, nonce);
            meets_target(&fin, &h.target_kp).then_some(Header { nonce, pow_extra: mix, ..*h })
        })
    }
}

/// Проверка работы обоих алгоритмов — её цепь получает через `set_pow`.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Default)]
pub struct Pows {
    pub rx: RandomX,
    pub kp: KawPow,
}

#[cfg(not(target_arch = "wasm32"))]
impl Pow for Pows {
    fn check(&self, h: &Header, seed: &Hash) -> bool {
        match h.algo {
            0 => h.pow_extra == [0; 32] && meets_target(&self.rx.hash(seed, &h.encode()), &h.target_rx),
            1 => self.kp.check(h),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_randomx_test_vector() {
        // Контрольный пример из официального репозитория RandomX (tests/tests.cpp, test a).
        let rx = RandomX::new();
        let got = rx.hash(b"test key 000", b"This is a test");
        let want = "639183aae1bf4c9a35884cb46b09cad9175f04efd7684e7262a0ac1c2f0b4e3f";
        let hex: String = got.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, want);
    }

    #[test]
    fn target_compare_is_big_endian() {
        let mut low = [0u8; 32];
        low[31] = 0xff;
        let mut target = [0u8; 32];
        target[30] = 1;
        assert!(meets_target(&low, &target));
        assert!(!meets_target(&[0xff; 32], &target));
    }

    #[test]
    fn chain_accepts_real_work_and_rejects_fake() {
        use nxc_chain::{Accepted, BlockError, Chain};
        use nxc_consensus::algo::Algo;
        use nxc_consensus::params::{REGTEST, REGTEST_POW_DIFFICULTY};
        let mut p = REGTEST.clone();
        p.check_pow = true;
        p.initial_difficulty[0] = REGTEST_POW_DIFFICULTY;
        let mut c = Chain::new(p.clone(), 1_700_000_000);
        let rx = RandomX::new();
        c.set_pow(Box::new(Pows { rx: rx.clone(), kp: KawPow::default() }));
        let ts = 1_700_000_000 + p.block_time_secs;
        // Высота 1 — очередь KawPoW: берём запасной выход, как узел.
        let b = c.template([1; 32], ts + p.fallback_after, Algo::RandomX);
        let seed = c.rx_seed(&c.tip(), 1);
        let mut nonce = 0;
        let found = loop {
            if let Some(h) = rx.mine(&nxc_chain::Header { nonce, ..b.header }, &seed, 64) {
                break h;
            }
            nonce += 64;
        };
        // Подделка: тот же блок с другим nonce, работа не сходится (почти наверняка).
        let mut fake = b.clone();
        fake.header = nxc_chain::Header { nonce: found.nonce + 1, ..found };
        let fake_hash = rx.hash(&seed, &fake.header.encode());
        if !meets_target(&fake_hash, &fake.header.target_rx) {
            assert_eq!(c.submit(fake, ts + p.fallback_after), Err(BlockError::BadPow));
        }
        let mut extra = b.clone();
        extra.header = nxc_chain::Header { pow_extra: [7; 32], ..found };
        assert_eq!(c.submit(extra, ts + p.fallback_after), Err(BlockError::BadPow), "у RandomX pow_extra нулевой");
        let mut real = b;
        real.header = found;
        assert_eq!(c.submit(real, ts + p.fallback_after), Ok(Accepted::Extended));
    }

    #[test]
    fn chain_accepts_real_kawpow_and_rejects_fake() {
        use nxc_chain::{Accepted, BlockError, Chain};
        use nxc_consensus::algo::Algo;
        use nxc_consensus::params::{REGTEST, REGTEST_POW_DIFFICULTY};
        let mut p = REGTEST.clone();
        p.check_pow = true;
        p.initial_difficulty = [REGTEST_POW_DIFFICULTY; 2];
        let mut c = Chain::new(p.clone(), 1_700_000_000);
        let pows = Pows::default();
        c.set_pow(Box::new(pows.clone()));
        let ts = 1_700_000_000 + p.block_time_secs;
        // Высота 1 — очередь KawPoW.
        let b = c.template([1; 32], ts, Algo::KawPow);
        let mut nonce = 0;
        let found = loop {
            if let Some(h) = pows.kp.mine(&nxc_chain::Header { nonce, ..b.header }, 16) {
                break h;
            }
            nonce += 16;
        };
        let mut bad_mix = b.clone();
        bad_mix.header = nxc_chain::Header { pow_extra: [9; 32], ..found };
        assert_eq!(c.submit(bad_mix, ts), Err(BlockError::BadPow), "чужой mix");
        let mut real = b;
        real.header = found;
        assert_eq!(c.submit(real, ts), Ok(Accepted::Extended));
    }
}
