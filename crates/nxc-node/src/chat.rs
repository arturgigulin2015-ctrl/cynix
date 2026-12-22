//! Хранилище чата сделок на узле (SPEC 4.5, J-127). Правило узла, не сети: в цепь ничего не пишется.
//!
//! Пишут только участники живой сделки (владелец, принявший), каждый — со своей подписью. Срок
//! хранения зависит от размера переписки самого участника (`Params::chat_ttl`): мусор одного не
//! сокращает жизнь сообщений другого. Узел видит только шифр. Файл `chats.dat` — чтобы перезапуск
//! не стирал переписку.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use nxc_consensus::Params;
use nxc_crypto::{Hash, PublicKey, hash};
use nxc_p2p::chat::{KEY, MESSAGE, Note};

/// Не чаще раза в столько секунд спрашивать пиров об одной сделке.
const ASK_EVERY_SECS: u64 = 10;

/// Переписка одного участника: его ключ чата и сообщения по времени.
#[derive(Default)]
struct Side {
    key: Option<Note>,
    messages: BTreeMap<(u64, Hash), Note>,
    /// Когда узел заметил, что сделки больше нет.
    gone: Option<u64>,
}

impl Side {
    /// Удалить лишнее: сверх предела — самые старые, затем просроченные. Удалили старое — размер
    /// меньше, и срок у остальных длиннее, поэтому он считается заново каждый раз.
    fn prune(&mut self, p: &Params, now: u64) -> bool {
        let mut bytes: u64 = self.messages.values().map(|n| n.data.len() as u64).sum();
        let before = self.messages.len();
        while let Some(e) = self.messages.first_entry() {
            if bytes <= p.chat_max_bytes && e.key().0 + p.chat_ttl(bytes) > now {
                break;
            }
            bytes -= e.remove().data.len() as u64;
        }
        before != self.messages.len()
    }
}

#[derive(Default)]
pub struct Chats {
    sides: HashMap<(Hash, PublicKey), Side>,
    asked: HashMap<Hash, u64>,
    file: Option<PathBuf>,
    dirty: bool,
}

/// Подпись не сошлась: пир прислал подделку.
#[derive(Debug, PartialEq, Eq)]
pub struct Forged;

impl Chats {
    /// Поднять с диска; просроченное отбрасывается. Испорченный хвост файла не мешает остальному.
    pub fn open(p: &Params, file: Option<PathBuf>, now: u64) -> Self {
        let mut c = Self::default();
        let bytes = file.as_ref().and_then(|f| std::fs::read(f).ok()).unwrap_or_default();
        let mut rest = &bytes[..];
        while let Some((len, tail)) = rest.split_first_chunk::<4>() {
            let Some((note, tail)) = tail.split_at_checked(u32::from_le_bytes(*len) as usize) else { break };
            if let Some(n) = Note::decode(note) {
                let _ = c.add(p, n, now);
            }
            rest = tail;
        }
        c.file = file;
        c.dirty = false;
        c
    }

    /// Принять записку участника сделки (это уже проверено). `Ok(true)` — новая, её стоит переслать.
    pub fn add(&mut self, p: &Params, n: Note, now: u64) -> Result<bool, Forged> {
        if n.data.is_empty() || n.data.len() as u64 > p.chat_item_bytes || n.time > now + p.chat_future_secs {
            return Ok(false);
        }
        let at = (n.offer, n.from);
        let side = self.sides.get(&at);
        if side.is_none() && self.sides.len() as u64 >= p.chat_sides {
            return Ok(false);
        }
        let id = (n.time, hash(&n.encode()));
        let known = side.is_some_and(|s| match n.kind {
            // Ключ чата постоянный (из слов кошелька): первого достаточно.
            KEY => s.key.is_some(),
            _ => s.messages.contains_key(&id) || s.messages.range((n.time.saturating_sub(59), [0; 32])..(n.time.saturating_add(60), [0; 32])).count() as u64 >= p.chat_per_minute,
        });
        if known || (n.kind == MESSAGE && n.time.saturating_add(p.chat_ttl_secs) <= now) {
            return Ok(false);
        }
        if !n.signature_ok() {
            return Err(Forged);
        }
        let side = self.sides.entry(at).or_default();
        let fresh = if n.kind == KEY {
            side.key = Some(n);
            true
        } else {
            side.messages.insert(id, n);
            side.prune(p, now);
            side.messages.contains_key(&id)
        };
        self.dirty |= fresh;
        Ok(fresh)
    }

    /// Всё по сделке: ключи участников и сообщения.
    pub fn of(&self, offer: &Hash) -> Vec<Vec<u8>> {
        self.notes().filter(|n| n.offer == *offer).map(Note::encode).collect()
    }

    /// Для узла, который только что подключился: ключи и сообщения за последний час — вдруг их
    /// написали, пока связи не было. Остальное он спросит сам, когда кошелёк откроет чат.
    pub fn recent(&self, now: u64, max_bytes: usize) -> Vec<Vec<u8>> {
        let mut left = max_bytes;
        self.notes().filter(|n| n.time + 3_600 > now).map(Note::encode).take_while(|b| { let ok = b.len() + 2 <= left; left = left.saturating_sub(b.len() + 2); ok }).collect()
    }

    fn notes(&self) -> impl Iterator<Item = &Note> {
        self.sides.values().flat_map(|s| s.key.iter().chain(s.messages.values()))
    }

    /// Пора ли спросить пиров об этой сделке.
    pub fn should_ask(&mut self, offer: Hash, now: u64) -> bool {
        self.asked.retain(|_, t| *t + ASK_EVERY_SECS > now);
        !self.asked.contains_key(&offer) && {
            self.asked.insert(offer, now);
            true
        }
    }

    /// Раз в несколько секунд: убрать просроченное и чаты закрытых сделок, записать на диск.
    pub fn sweep(&mut self, p: &Params, now: u64, live: impl Fn(&Hash) -> bool) {
        let mut changed = false;
        self.sides.retain(|(offer, _), s| {
            changed |= s.prune(p, now);
            if live(offer) {
                s.gone = None;
                return true;
            }
            let keep = *s.gone.get_or_insert(now) + p.chat_closed_secs > now;
            changed |= !keep;
            keep
        });
        self.dirty |= changed;
        if self.dirty {
            self.dirty = self.save().is_err();
        }
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(f) = &self.file else { return Ok(()) };
        let mut b = Vec::new();
        for n in self.notes().map(Note::encode) {
            b.extend_from_slice(&(n.len() as u32).to_le_bytes());
            b.extend_from_slice(&n);
        }
        let tmp = f.with_extension("tmp");
        std::fs::write(&tmp, b)?;
        std::fs::rename(tmp, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_consensus::params::MAINNET as P;
    use nxc_crypto::Keypair;

    const DAY: u64 = 86_400;
    const T: u64 = 100 * DAY;
    const OFFER: Hash = [7; 32];

    fn msg(who: u8, time: u64, len: usize) -> Note {
        Note::new(&Keypair::from_secret(&[who; 32]), OFFER, MESSAGE, time, vec![1; len])
    }

    /// `n` сообщений по 512 байт, по одному в минуту, последнее — в `T`.
    fn filled(n: u64) -> Chats {
        let mut c = Chats::default();
        for i in 0..n {
            assert_eq!(c.add(&P, msg(1, T - (n - 1 - i) * 60, 512), T), Ok(true));
        }
        c
    }

    fn count(c: &mut Chats, now: u64) -> usize {
        c.sweep(&P, now, |_| true);
        c.of(&OFFER).len()
    }

    #[test]
    fn small_chat_lives_a_week_big_one_less() {
        assert_eq!([0, 8, 16, 32, 64].map(|kb| P.chat_ttl(kb * 1_024)), [7 * DAY, 7 * DAY, 7 * DAY / 2, 7 * DAY / 4, 7 * DAY / 8]);
        let mut small = filled(16); // 8 КБ
        assert_eq!(count(&mut small, T + 7 * DAY - 3_600), 16);
        assert_eq!(count(&mut small, T + 7 * DAY), 0);
        let mut big = filled(128); // 64 КБ: старые уходят раньше, но остаток, ставший маленьким, живёт дольше
        assert_eq!(count(&mut big, T), 128);
        let left = count(&mut big, T + 7 * DAY / 2);
        assert!((1..=32).contains(&left), "осталось {left}");
        assert_eq!(count(&mut big, T + 7 * DAY), 0);
    }

    #[test]
    fn over_limit_drops_oldest_and_only_own() {
        let mut c = filled(128);
        assert_eq!(c.add(&P, msg(2, T - DAY, 100), T), Ok(true), "второй участник");
        assert_eq!(c.add(&P, msg(1, T + 60, 512), T + 60), Ok(true));
        assert_eq!(count(&mut c, T + 60), 129);
        assert!(!c.of(&OFFER).contains(&msg(1, T - 127 * 60, 512).encode()), "самое старое удалено");
        assert!(c.of(&OFFER).contains(&msg(2, T - DAY, 100).encode()), "чужая переписка не пострадала");
        assert_eq!(c.add(&P, msg(1, T - 200 * 60, 512), T), Ok(false), "старее всех при полном ящике — не новое");
    }

    #[test]
    fn rejects_repeat_flood_future_expired_and_forged() {
        let mut c = Chats::default();
        assert_eq!(c.add(&P, msg(1, T, 10), T), Ok(true));
        assert_eq!(c.add(&P, msg(1, T, 10), T), Ok(false), "повтор");
        for i in 1..P.chat_per_minute as usize {
            assert_eq!(c.add(&P, msg(1, T, 10 + i), T), Ok(true));
        }
        assert_eq!(c.add(&P, msg(1, T + 1, 10), T), Ok(false), "чаще 20 в минуту");
        assert_eq!(c.add(&P, msg(1, T + 60, 10), T), Ok(true));
        assert_eq!(c.add(&P, msg(2, T + P.chat_future_secs + 1, 10), T), Ok(false), "из будущего");
        assert_eq!(c.add(&P, msg(2, u64::MAX, 10), T), Ok(false));
        assert_eq!(c.add(&P, msg(2, T - 7 * DAY, 10), T), Ok(false), "просроченное не возвращается");
        assert_eq!(c.add(&P, msg(2, T, 513), T), Ok(false), "длинное");
        let mut b = msg(2, T, 10).encode();
        *b.last_mut().unwrap() ^= 1;
        assert_eq!(c.add(&P, Note::decode(&b).unwrap(), T), Err(Forged));
    }

    #[test]
    fn survives_restart_and_goes_after_deal_closes() {
        let f = std::env::temp_dir().join(format!("cynix-chat-test-{}.dat", std::process::id()));
        let mut c = Chats::open(&P, Some(f.clone()), T);
        c.add(&P, Note::new(&Keypair::from_secret(&[1; 32]), OFFER, KEY, T, vec![5; 32]), T).unwrap();
        c.add(&P, msg(1, T, 50), T).unwrap();
        c.sweep(&P, T, |_| true);
        let mut again = Chats::open(&P, Some(f.clone()), T + DAY);
        assert_eq!(again.of(&OFFER).len(), 2);
        // Обрезанный файл: целые записки остаются.
        let b = std::fs::read(&f).unwrap();
        std::fs::write(&f, &b[..b.len() - 1]).unwrap();
        assert_eq!(Chats::open(&P, Some(f.clone()), T).of(&OFFER).len(), 1);
        // Сделка закрыта: час запаса на смену ветки, потом чат удаляется.
        again.sweep(&P, T + DAY, |_| false);
        assert_eq!(again.of(&OFFER).len(), 2);
        again.sweep(&P, T + DAY + P.chat_closed_secs, |_| false);
        assert!(again.of(&OFFER).is_empty());
        let _ = std::fs::remove_file(f);
    }
}
