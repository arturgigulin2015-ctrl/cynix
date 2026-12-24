//! Запросы на подпись счетов с несколькими подписями (SPEC 2.5, 2.6) и заявки на вход в сейф. Правило узла, не сети: участники
//! подписывают в разное время, а узел хранит недособранный перевод и отдаёт его остальным.
//!
//! Место занимает только тот, у кого на счёте есть деньги, и только участник своей верной подписью;
//! один участник — не больше `multi_per_signer` запросов на счёт, чтобы укравший один ключ не
//! вытеснил запросы остальных. Файл `multi.dat` переживает перезапуск.

use std::collections::HashMap;
use std::path::PathBuf;

use nxc_chain::{Transfer, Tx};
use nxc_consensus::Params;
use nxc_crypto::{Hash, PublicKey};
use nxc_p2p::join::Join;

#[derive(Default)]
pub struct Requests {
    /// Номер запроса → когда впервые замечен, перевод с собранными подписями.
    items: HashMap<Hash, (u64, Transfer)>,
    /// Заявки: (сейф, кто просится).
    joins: HashMap<(Hash, PublicKey), Join>,
    file: Option<PathBuf>,
    dirty: bool,
}

/// Подпись не сошлась: прислали подделку.
#[derive(Debug, PartialEq, Eq)]
pub struct Forged;

fn encode(seen: u64, t: &Transfer) -> Vec<u8> {
    [&seen.to_le_bytes()[..], &t.encode()].concat()
}

/// Запрос из сообщения; `None` — не разобрать или это не запрос.
pub fn decode(p: &Params, b: &[u8]) -> Option<(u64, Transfer)> {
    let (seen, tx) = b.split_first_chunk::<8>()?;
    match Tx::decode(tx, p.max_memo_bytes as usize).ok()? {
        Tx::Transfer(t) if t.as_multi().is_some() || t.as_vault().is_some() => Some((u64::from_le_bytes(*seen), t)),
        _ => None,
    }
}

impl Requests {
    pub fn open(p: &Params, file: PathBuf, now: u64) -> Self {
        let mut r = Self::default();
        let bytes = std::fs::read(&file).unwrap_or_default();
        let mut rest = &bytes[..];
        while let Some((len, tail)) = rest.split_first_chunk::<4>() {
            let Some((item, tail)) = tail.split_at_checked(u32::from_le_bytes(*len) as usize) else { break };
            if let Some((seen, t)) = decode(p, item) {
                let _ = r.add(p, seen, t, now);
            } else if let Some(j) = Join::decode(item) {
                let _ = r.add_join(p, j, now, true);
            }
            rest = tail;
        }
        r.file = Some(file);
        r.dirty = false;
        r
    }

    /// Принять запрос (что он имеет смысл, уже проверила цепь). `Some` — новое: переслать остальным.
    pub fn add(&mut self, p: &Params, seen: u64, t: Transfer, now: u64) -> Result<Option<Vec<u8>>, Forged> {
        let id = t.request_id();
        let seen = self.items.get(&id).map_or(seen, |x| x.0.min(seen)).min(now);
        if seen + p.multi_ttl_secs <= now {
            return Ok(None);
        }
        if !t.request_ok() {
            return Err(Forged);
        }
        let mut all = t;
        if let Some((_, old)) = self.items.get(&id) {
            let mut joined = old.clone();
            if !joined.merge(&all) {
                return Ok(None);
            }
            all = joined;
        } else if self.items.len() as u64 >= p.multi_max {
            return Ok(None);
        }
        let others: Vec<Vec<PublicKey>> = self.items.iter().filter(|(k, (_, o))| **k != id && o.from == all.from).map(|(_, (_, o))| o.signers()).collect();
        let full = all.signers().iter().any(|s| others.iter().filter(|o| o.contains(s)).count() as u64 >= p.multi_per_signer);
        if full {
            return Ok(None);
        }
        let bytes = encode(seen, &all);
        self.items.insert(id, (seen, all));
        self.dirty = true;
        Ok(Some(bytes))
    }

    /// Запросы, которые касаются ключа: он участник или это адрес самого счёта.
    /// `member` — участник ли он сейфа с этим адресом: это знает цепь.
    pub fn of(&self, key: &PublicKey, member: impl Fn(&PublicKey) -> bool) -> Vec<Vec<u8>> {
        self.items.values().filter(|(_, t)| t.from == *key || t.as_multi().is_some_and(|m| m.keys.contains(key)) || t.as_vault().is_some() && member(&t.from)).map(|(s, t)| encode(*s, t)).collect()
    }

    /// Принять заявку на вход (что сейф есть и человек ещё не в нём, уже проверила цепь). Мест
    /// `vault_joins` на сейф; ещё столько же — для тех, у кого есть монеты (`funded`), чтобы
    /// заявки с пустых адресов не закрыли вход всем.
    pub fn add_join(&mut self, p: &Params, j: Join, now: u64, funded: bool) -> Result<bool, Forged> {
        let at = (j.vault, j.key);
        let places = if funded { 2 * p.vault_joins } else { p.vault_joins };
        if j.time > now + p.chat_future_secs || j.time + p.multi_ttl_secs <= now || j.name.len() as u64 > p.vault_name_bytes || self.joins.get(&at).is_some_and(|o| o.time >= j.time) {
            return Ok(false);
        }
        if !self.joins.contains_key(&at) && (self.joins.len() as u64 >= p.multi_max || self.joins.keys().filter(|k| k.0 == j.vault).count() as u64 >= places) {
            return Ok(false);
        }
        if !j.signature_ok() {
            return Err(Forged);
        }
        self.joins.insert(at, j);
        self.dirty = true;
        Ok(true)
    }

    /// Заявки в сейф `vault` или от ключа `key`.
    pub fn joins(&self, wanted: impl Fn(&Join) -> bool) -> Vec<&Join> {
        self.joins.values().filter(|j| wanted(j)).collect()
    }

    /// Всё — новому узлу, не больше `max_bytes`.
    pub fn all(&self, max_bytes: usize) -> Vec<Vec<u8>> {
        let mut left = max_bytes;
        self.items.values().map(|(s, t)| encode(*s, t)).take_while(|b| { let ok = b.len() + 2 <= left; left = left.saturating_sub(b.len() + 2); ok }).collect()
    }

    /// Убрать просроченное и уже ненужное (`open` — цепь ещё примет), записать на диск.
    pub fn sweep(&mut self, p: &Params, now: u64, open: impl Fn(&Transfer) -> bool, waits: impl Fn(&Join) -> bool) {
        let before = self.items.len() + self.joins.len();
        self.joins.retain(|_, j| j.time + p.multi_ttl_secs > now && waits(j));
        self.items.retain(|_, (seen, t)| *seen + p.multi_ttl_secs > now && open(t));
        self.dirty |= before != self.items.len() + self.joins.len();
        if self.dirty {
            self.dirty = self.save().is_err();
        }
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(f) = &self.file else { return Ok(()) };
        let mut b = Vec::new();
        for x in self.items.values().map(|(s, t)| encode(*s, t)).chain(self.joins.values().map(Join::encode)) {
            b.extend_from_slice(&(x.len() as u32).to_le_bytes());
            b.extend_from_slice(&x);
        }
        let tmp = f.with_extension("tmp");
        std::fs::write(&tmp, b)?;
        std::fs::rename(tmp, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_chain::Multi;
    use nxc_consensus::params::TRIAL as P;
    use nxc_crypto::Keypair;

    const T: u64 = 1_000_000;

    fn key(i: u8) -> Keypair {
        Keypair::from_secret(&[i; 32])
    }

    fn request(amount: u64, signers: &[u8]) -> Transfer {
        let m = Multi::new(2, (1..=3).map(|i| key(i).public()).collect()).unwrap();
        let mut t = Transfer::multi(m, 2, 0, 1, [9; 32], amount, vec![]);
        for s in signers {
            assert!(t.add_signature(&key(*s)));
        }
        t
    }

    #[test]
    fn signatures_from_two_devices_meet() {
        let mut r = Requests::default();
        assert!(r.add(&P, T, request(5, &[1]), T).unwrap().is_some());
        assert_eq!(r.add(&P, T, request(5, &[1]), T), Ok(None), "повтор не рассылается");
        let joined = r.add(&P, T, request(5, &[3]), T).unwrap().unwrap();
        assert!(decode(&P, &joined).unwrap().1.signature_ok(), "две подписи вместе");
        assert_eq!((r.of(&key(2).public(), |_| false).len(), r.of(&request(5, &[]).from, |_| false).len(), r.of(&key(4).public(), |_| false).len()), (1, 1, 0));
    }

    #[test]
    fn forged_flood_and_expired() {
        let mut r = Requests::default();
        let bad = Transfer { amount: 6, ..request(5, &[1]) };
        assert_eq!(r.add(&P, T, bad, T), Err(Forged));
        assert_eq!(r.add(&P, T, request(5, &[]), T), Err(Forged), "без подписи участника");
        for i in 0..5 {
            assert_eq!(r.add(&P, T, request(10 + i, &[1]), T).unwrap().is_some(), i < P.multi_per_signer, "{i}");
        }
        assert!(r.add(&P, T, request(50, &[2]), T).unwrap().is_some(), "другому участнику место есть");
        assert_eq!(r.add(&P, T - P.multi_ttl_secs, request(60, &[3]), T), Ok(None), "старый");
        r.sweep(&P, T, |t| t.amount == 50, |_| true);
        assert_eq!(r.all(1 << 20).len(), 1);
        r.sweep(&P, T + P.multi_ttl_secs, |_| true, |_| true);
        assert!(r.all(1 << 20).is_empty());
    }

    fn join(i: u8, time: u64) -> Join {
        Join::new(&key(i), [7; 32], time, [0; 64], "Имя".into())
    }

    #[test]
    fn joins_limits_and_expiry() {
        let mut r = Requests::default();
        assert_eq!(r.add_join(&P, join(1, T), T, false), Ok(true));
        assert_eq!(r.add_join(&P, join(1, T), T, false), Ok(false), "повтор");
        assert_eq!(r.add_join(&P, { let mut j = join(2, T); j.name = "Другой".into(); j }, T, false), Err(Forged));
        for i in 2..=P.vault_joins as u8 {
            assert_eq!(r.add_join(&P, join(i, T), T, false), Ok(true));
        }
        let next = P.vault_joins as u8 + 1;
        assert_eq!(r.add_join(&P, join(next, T), T, false), Ok(false), "мест нет");
        assert_eq!(r.add_join(&P, join(next, T), T, true), Ok(true), "с монетами место есть");
        r.sweep(&P, T, |_| true, |j| j.key == key(1).public());
        assert_eq!(r.joins(|j| j.vault == [7; 32]).len(), 1);
        r.sweep(&P, T + P.multi_ttl_secs, |_| true, |_| true);
        assert!(r.joins(|_| true).is_empty());
    }

    #[test]
    fn survives_restart() {
        let f = std::env::temp_dir().join(format!("cynix-multi-{}.dat", std::process::id()));
        let mut r = Requests::open(&P, f.clone(), T);
        r.add(&P, T, request(5, &[2]), T).unwrap();
        r.add_join(&P, join(4, T), T, false).unwrap();
        r.sweep(&P, T, |_| true, |_| true);
        let again = Requests::open(&P, f.clone(), T + 5);
        assert_eq!((again.all(1 << 20), again.joins(|_| true)), (r.all(1 << 20), r.joins(|_| true)));
        let _ = std::fs::remove_file(f);
    }
}
