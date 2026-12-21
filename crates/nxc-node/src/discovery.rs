//! Поиск пиров (J-116, SPEC 7.1).
//!
//! - **Адресная книга:** адреса узлов, которые узнали от пиров (`Addrs`), от самих узлов
//!   (`Listen` — «я слушаю этот порт») и в локальной сети. Хранится в `peers.txt` в папке данных.
//! - **Исходящие:** держим `outbound_peers` (8) исходящих соединений; не хватает — выбираем из
//!   книги случайно, по одной из разных подсетей /16 (`select_peers`: защита от того, чтобы все
//!   соединения достались одному хозяину). Не ответил — адрес удаляется из книги.
//! - **Локальная сеть:** раз в 30 с — широковещательный вопрос по UDP «кто здесь Cynix?»;
//!   узлы рядом отвечают своим портом.
//!
//! Новость (блок, перевод) каждый узел пересылает всем своим пирам — она обходит сеть за
//! несколько шагов, даже если кто-то по дороге не передал.

use std::collections::{HashMap, HashSet};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nxc_consensus::Params;
use nxc_p2p::{PeerAddr, select_peers};

use crate::{Node, log, unix_ms};

pub struct Net {
    /// Случайный номер узла: пришёл свой же — соединились сами с собой.
    pub id: u64,
    /// Порт, который узел слушает (`--listen`); без него узел только подключается сам.
    pub port: Option<u16>,
    /// Адрес → когда последний раз точно был в сети (секунды; 0 — только слышали о нём).
    book: Mutex<HashMap<String, u64>>,
    file: Option<PathBuf>,
    /// Адреса, к которым сейчас есть (или идёт) исходящее соединение.
    out: Mutex<HashSet<String>>,
    /// Свои адреса (соединились сами с собой) — больше не запоминать и не набирать.
    own: Mutex<HashSet<String>>,
    rng: Mutex<u64>,
}

fn now() -> u64 {
    (unix_ms() / 1000) as u64
}

impl Net {
    pub fn new(port: Option<u16>, file: Option<PathBuf>) -> Self {
        let seed = nxc_crypto::hash_parts(&[&unix_ms().to_le_bytes(), &std::process::id().to_le_bytes()]);
        let id = u64::from_le_bytes(seed[..8].try_into().expect("8 байт"));
        Self { id, port, book: Mutex::new(HashMap::new()), file, out: Mutex::new(HashSet::new()), own: Mutex::new(HashSet::new()), rng: Mutex::new(id | 1) }
    }

    fn rand(&self, n: usize) -> usize {
        let mut x = self.rng.lock().expect("случайность");
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        (*x % n.max(1) as u64) as usize
    }

    /// Запомнить адрес. `seen` — точно в сети сейчас (узел сам сказал свой порт или ответил в
    /// локальной сети). Из одной подсети /16 — не больше `addrs_per_group` адресов.
    pub fn learn(&self, p: &Params, addr: &str, seen: bool) {
        let Ok(SocketAddr::V4(sa)) = addr.parse::<SocketAddr>() else { return };
        let ip = sa.ip();
        if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() || sa.port() == 0 {
            return;
        }
        let key = sa.to_string();
        if self.own.lock().expect("свои").contains(&key) {
            return;
        }
        let mut book = self.book.lock().expect("книга");
        if let Some(t) = book.get_mut(&key) {
            if seen {
                *t = now();
            }
            return;
        }
        let group = [ip.octets()[0], ip.octets()[1]];
        let same = book.keys().filter(|k| k.parse::<SocketAddr>().is_ok_and(|s| matches!(s, SocketAddr::V4(v) if [v.ip().octets()[0], v.ip().octets()[1]] == group))).count();
        if book.len() as u64 >= p.addr_book_size || same as u64 >= p.addrs_per_group {
            return;
        }
        book.insert(key, if seen { now() } else { 0 });
    }

    pub fn forget(&self, addr: &str) {
        self.book.lock().expect("книга").remove(addr);
    }

    /// Это наш собственный адрес: убрать и больше не брать.
    pub fn mark_own(&self, addr: &str) {
        self.own.lock().expect("свои").insert(addr.to_string());
        self.forget(addr);
    }

    /// До `n` адресов для пира: сначала те, что недавно были в сети.
    pub fn sample(&self, n: usize) -> Vec<String> {
        let book = self.book.lock().expect("книга");
        let mut v: Vec<(&String, &u64)> = book.iter().collect();
        v.sort_by_key(|(_, t)| std::cmp::Reverse(**t));
        v.into_iter().take(n).map(|(a, _)| a.clone()).collect()
    }

    pub fn dialing(&self, addr: &str) {
        self.out.lock().expect("исходящие").insert(addr.to_string());
    }

    fn load(&self, p: &Params) {
        let Some(f) = &self.file else { return };
        for line in std::fs::read_to_string(f).unwrap_or_default().lines() {
            if let Some((a, t)) = line.split_once(' ') {
                self.learn(p, a, false);
                if let (Ok(t), Some(e)) = (t.parse::<u64>(), self.book.lock().expect("книга").get_mut(a)) {
                    *e = t;
                }
            }
        }
    }

    fn save(&self) {
        let Some(f) = &self.file else { return };
        let body: String = self.book.lock().expect("книга").iter().map(|(a, t)| format!("{a} {t}\n")).collect();
        let tmp = f.with_extension("tmp");
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(tmp, f);
        }
    }
}

/// Запустить поиск пиров: исходящие из книги и вопрос в локальной сети.
pub fn start(node: Arc<Node>) {
    node.net.load(&node.p);
    {
        let node = node.clone();
        std::thread::spawn(move || loop {
            keep_outbound(&node);
            node.net.save();
            std::thread::sleep(Duration::from_secs(10));
        });
    }
    if let Some(port) = node.net.port {
        lan(node, port);
    }
}

fn keep_outbound(node: &Arc<Node>) {
    let net = &node.net;
    let busy = net.out.lock().expect("исходящие").clone();
    let need = node.p.outbound_peers.saturating_sub(busy.len() as u64);
    if need == 0 {
        return;
    }
    let candidates: Vec<(String, PeerAddr)> = net
        .book
        .lock()
        .expect("книга")
        .keys()
        .filter(|a| !busy.contains(*a))
        .filter_map(|a| match a.parse::<SocketAddr>() {
            Ok(SocketAddr::V4(v)) => Some((a.clone(), PeerAddr { ip: v.ip().octets(), onion: false })),
            _ => None,
        })
        .collect();
    let addrs: Vec<PeerAddr> = candidates.iter().map(|(_, p)| *p).collect();
    let chosen = select_peers(&node.p, &addrs, |n| net.rand(n));
    for pick in chosen.into_iter().take(need as usize) {
        // Из выбранной подсети — случайный адрес с этим IP (портов может быть несколько).
        let same: Vec<&String> = candidates.iter().filter(|(_, p)| *p == pick).map(|(a, _)| a).collect();
        let Some(addr) = same.get(net.rand(same.len())).map(|a| (*a).clone()) else { continue };
        net.dialing(&addr);
        let node = node.clone();
        std::thread::spawn(move || {
            match addr.parse::<SocketAddr>().map(|sa| TcpStream::connect_timeout(&sa, Duration::from_secs(5))) {
                Ok(Ok(s)) => {
                    log(&format!("новый пир из адресной книги: {addr}"));
                    node.handle(s);
                }
                _ => node.net.forget(&addr),
            }
            node.net.out.lock().expect("исходящие").remove(&addr);
        });
    }
}

/// Поиск в локальной сети: вопрос «CYNIX?<сеть>» широковещательно на соседние порты,
/// ответ «CYNIX!<сеть>:<порт>:<номер>». Не открылся UDP — просто без этого.
fn lan(node: Arc<Node>, port: u16) {
    let Ok(sock) = UdpSocket::bind(("0.0.0.0", port)) else { return };
    let _ = sock.set_broadcast(true);
    let Ok(sender) = sock.try_clone() else { return };
    let chain = node.p.chain_id;
    std::thread::spawn(move || loop {
        let ask = format!("CYNIX?{chain}");
        // Соседние порты — второе окно лаунчера на этом же компьютере слушает 9334 и дальше.
        for q in port.saturating_sub(8)..=port.saturating_add(8) {
            let _ = sender.send_to(ask.as_bytes(), ("255.255.255.255", q));
        }
        std::thread::sleep(Duration::from_secs(30));
    });
    std::thread::spawn(move || {
        let mut buf = [0u8; 128];
        while let Ok((n, from)) = sock.recv_from(&mut buf) {
            let msg = String::from_utf8_lossy(&buf[..n]).to_string();
            if msg == format!("CYNIX?{chain}") {
                let _ = sock.send_to(format!("CYNIX!{chain}:{port}:{}", node.net.id).as_bytes(), from);
            } else if let Some(rest) = msg.strip_prefix(&format!("CYNIX!{chain}:"))
                && let Some((p, id)) = rest.split_once(':')
                && id.parse::<u64>().is_ok_and(|id| id != node.net.id)
                && let Ok(p) = p.parse::<u16>()
            {
                node.net.learn(&node.p, &format!("{}:{p}", from.ip()), true);
            }
        }
    });
}
