//! Правила сети Cynix без сокетов (SPEC 7, 10.5; J-032). Настоящий транспорт (libp2p, Tor)
//! подключится к этим функциям позже — сами правила проверяются уже сейчас.
//!
//! - `select_peers`: исходящие пиры из разных подсетей /16 — защита от eclipse (SPEC 7.2).
//! - `RateLimit`: ограничение частоты сообщений от пира — защита от спама.
//! - `upgrade_allowed`: программа обновляется только на более новую версию (SPEC 10.5).
//! - `proto`: сообщения между узлами и кошельками по TCP (J-034, J-038, J-043).

pub mod app;
pub mod chat;
pub mod join;
pub mod proto;

use std::collections::HashSet;

use nxc_consensus::Params;

/// Адрес пира: IPv4 и признак onion (у onion подсети нет — считаются одной группой).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PeerAddr {
    pub ip: [u8; 4],
    pub onion: bool,
}

impl PeerAddr {
    /// Группа для разнообразия: подсеть /16 или «onion».
    pub const fn group(&self) -> Option<[u8; 2]> {
        if self.onion { None } else { Some([self.ip[0], self.ip[1]]) }
    }
}

/// Выбрать до `outbound_peers` пиров: сначала случайная **группа** (подсеть /16 или onion),
/// потом адрес из неё. Группа выбирается равновероятно, сколько бы адресов в ней ни было,
/// поэтому тысячи адресов атакующего в нескольких подсетях не перевешивают честных.
/// `pick(n)` — случайное число от 0 до n − 1 (генератор узла).
pub fn select_peers(p: &Params, candidates: &[PeerAddr], mut pick: impl FnMut(usize) -> usize) -> Vec<PeerAddr> {
    let mut seen: HashSet<Option<[u8; 2]>> = HashSet::new();
    let mut groups: Vec<Vec<PeerAddr>> = Vec::new();
    let mut index: std::collections::HashMap<Option<[u8; 2]>, usize> = std::collections::HashMap::new();
    for a in candidates {
        if seen.insert(a.group()) {
            index.insert(a.group(), groups.len());
            groups.push(Vec::new());
        }
        groups[index[&a.group()]].push(*a);
    }
    let mut out = Vec::new();
    while (out.len() as u64) < p.outbound_peers && !groups.is_empty() {
        let g = groups.swap_remove(pick(groups.len()));
        out.push(g[pick(g.len())]);
    }
    out
}

/// Таблица известных адресов: из каждой группы (подсеть /16 или onion) — не больше
/// `addrs_per_group`, остальные отбрасываются. Порядок сохраняется.
pub fn address_table(p: &Params, addrs: &[PeerAddr]) -> Vec<PeerAddr> {
    let mut count: std::collections::HashMap<Option<[u8; 2]>, u64> = std::collections::HashMap::new();
    addrs
        .iter()
        .filter(|a| {
            let c = count.entry(a.group()).or_insert(0);
            *c += 1;
            *c <= p.addrs_per_group
        })
        .copied()
        .collect()
}

/// Ограничение частоты сообщений одного пира: «ведро с жетонами» в целых миллижетонах.
#[derive(Debug, Clone)]
pub struct RateLimit {
    tokens_milli: u64,
    last_ms: u64,
    strikes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Accept,
    Drop,
    /// Пир отключается и попадает в бан.
    Ban,
}

impl RateLimit {
    pub fn new(p: &Params, now_ms: u64) -> Self {
        Self { tokens_milli: p.msg_burst * 1_000, last_ms: now_ms, strikes: 0 }
    }

    pub fn on_message(&mut self, p: &Params, now_ms: u64) -> Verdict {
        let refill = now_ms.saturating_sub(self.last_ms) * p.msg_rate_per_sec;
        self.tokens_milli = (self.tokens_milli + refill).min(p.msg_burst * 1_000);
        self.last_ms = now_ms;
        if self.tokens_milli >= 1_000 {
            self.tokens_milli -= 1_000;
            self.strikes = 0;
            Verdict::Accept
        } else {
            self.strikes += 1;
            if self.strikes >= p.msg_strikes_to_ban { Verdict::Ban } else { Verdict::Drop }
        }
    }
}

/// Версия программы `major.minor.patch`.
pub type Version = (u32, u32, u32);

/// Обновление разрешено только на строго более новую версию: откатиться на старую
/// (например, с известной дырой) лаунчер не даст (SPEC 10.5).
pub fn upgrade_allowed(current: Version, candidate: Version) -> bool {
    candidate > current
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_consensus::params::MAINNET;

    fn ip(a: u8, b: u8, c: u8) -> PeerAddr {
        PeerAddr { ip: [a, b, c, 1], onion: false }
    }

    #[test]
    fn one_peer_per_subnet() {
        let c = [ip(1, 1, 1), ip(1, 1, 2), ip(1, 1, 3), ip(2, 2, 1), PeerAddr { ip: [0; 4], onion: true }, PeerAddr { ip: [9; 4], onion: true }];
        let got = select_peers(&MAINNET, &c, |_| 0);
        assert_eq!(got.len(), 3, "одна из 1.1/16, одна из 2.2/16, одна onion");
    }

    #[test]
    fn address_table_caps_each_subnet() {
        let flood: Vec<PeerAddr> = (0..1_000).map(|i| ip(200, (i % 3) as u8, (i / 3) as u8)).chain([ip(5, 5, 5)]).collect();
        let t = address_table(&MAINNET, &flood);
        assert_eq!(t.len() as u64, 3 * MAINNET.addrs_per_group + 1, "по 8 из каждой подсети атакующего + честный");
    }

    #[test]
    fn rate_limit_drops_then_bans() {
        let p = &MAINNET;
        let mut r = RateLimit::new(p, 0);
        let accepted = (0..1_000).filter(|_| r.on_message(p, 0) == Verdict::Accept).count() as u64;
        assert_eq!(accepted, p.msg_burst, "всплеск — не больше запаса");
        let mut r = RateLimit::new(p, 0);
        let mut v = Verdict::Accept;
        for _ in 0..10_000 {
            v = r.on_message(p, 0);
            if v == Verdict::Ban {
                break;
            }
        }
        assert_eq!(v, Verdict::Ban);
        // Честный пир: 40 сообщений в секунду — всё принимается.
        let mut r = RateLimit::new(p, 0);
        assert!((0..4_000).all(|i| r.on_message(p, i * 25) == Verdict::Accept));
    }

    #[test]
    fn no_rollback() {
        assert!(upgrade_allowed((1, 2, 3), (1, 2, 4)));
        assert!(upgrade_allowed((1, 2, 3), (2, 0, 0)));
        assert!(!upgrade_allowed((1, 2, 3), (1, 2, 3)));
        assert!(!upgrade_allowed((1, 2, 3), (1, 1, 9)), "откат запрещён");
    }
}
