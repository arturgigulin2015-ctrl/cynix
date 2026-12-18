//! Синхронизация устройств с одним кошельком (J-079).
//!
//! 1. Ключ и «ящик» выводятся из 12 слов: их знает только тот, у кого есть этот кошелёк.
//! 2. Через узел устройства обмениваются зашифрованными записками: «я здесь» и «хочу
//!    синхронизироваться с тобой» (адреса для прямого соединения — только внутри шифра).
//! 3. Когда оба подтвердили, они соединяются напрямую; всё, что идёт по соединению, зашифровано
//!    ключом сеанса из общего ключа и случайных чисел обеих сторон.
//! 4. Передаются файлы кошельков (они и так зашифрованы своими паролями) и их имена.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use nxc_crypto::hash_parts;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

/// Больше этого одним кадром не передаём (несколько файлов кошельков с именами).
const MAX_FRAME: usize = 1 << 20;

/// Ключ шифрования и ящик на узле для кошелька с этими словами.
pub fn keys(words: &str) -> ([u8; 32], [u8; 32]) {
    let key = hash_parts(&[b"cynix-device-sync-v1", words.as_bytes()]);
    (key, hash_parts(&[b"mailbox", &key]))
}

/// Записка в ящике. `want` — номер устройства, с которым это устройство согласно синхронизироваться.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: String,
    pub name: String,
    pub want: String,
    pub port: u16,
    pub addrs: Vec<String>,
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| *c != '|' && *c != ',' && !c.is_control()).collect()
}

fn seal(key: &[u8; 32], nonce: [u8; 12], plain: &[u8]) -> Vec<u8> {
    ChaCha20Poly1305::new(Key::from_slice(key)).encrypt(Nonce::from_slice(&nonce), plain).expect("шифрование в памяти не падает")
}

fn open(key: &[u8; 32], nonce: [u8; 12], data: &[u8]) -> Option<Vec<u8>> {
    ChaCha20Poly1305::new(Key::from_slice(key)).decrypt(Nonce::from_slice(&nonce), data).ok()
}

impl Note {
    pub fn seal(&self, key: &[u8; 32]) -> Vec<u8> {
        let text = format!("{}|{}|{}|{}|{}", clean(&self.id), clean(&self.name), clean(&self.want), self.port, self.addrs.iter().map(|a| clean(a)).collect::<Vec<_>>().join(","));
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).expect("случайность ОС");
        [&nonce[..], &seal(key, nonce, text.as_bytes())].concat()
    }

    /// Чужие записки (другой кошелёк, мусор) не расшифруются — `None`.
    pub fn open(key: &[u8; 32], data: &[u8]) -> Option<Self> {
        let nonce: [u8; 12] = data.get(..12)?.try_into().ok()?;
        let text = String::from_utf8(open(key, nonce, &data[12..])?).ok()?;
        let mut f = text.split('|');
        Some(Self {
            id: f.next()?.into(),
            name: f.next()?.into(),
            want: f.next()?.into(),
            port: f.next()?.parse().ok()?,
            addrs: f.next()?.split(',').filter(|a| !a.is_empty()).map(String::from).collect(),
        })
    }
}

/// Адрес в домашней сети: ОС выбирает его для пути к узлу (пакет не отправляется).
pub fn local_ip(node: &str) -> Option<String> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect(node).ok()?;
    Some(s.local_addr().ok()?.ip().to_string())
}

/// Зашифрованное соединение двух устройств.
pub struct Session {
    stream: TcpStream,
    key: [u8; 32],
    send_dir: u8,
    sent: u64,
    got: u64,
}

impl Session {
    /// Обменяться случайными числами и проверить, что у другой стороны тот же ключ.
    fn start(mut stream: TcpStream, key: &[u8; 32], dialer: bool, my_id: &str, peer_id: &str) -> std::io::Result<Self> {
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        stream.set_nodelay(true)?;
        let mut mine = [0u8; 16];
        getrandom::fill(&mut mine).expect("случайность ОС");
        stream.write_all(&mine)?;
        let mut theirs = [0u8; 16];
        stream.read_exact(&mut theirs)?;
        let (a, b) = if dialer { (mine, theirs) } else { (theirs, mine) };
        let mut s = Self { stream, key: hash_parts(&[b"session", key, &a, &b]), send_dir: u8::from(!dialer), sent: 0, got: 0 };
        s.send(my_id.as_bytes())?;
        if s.recv()? != peer_id.as_bytes() {
            return Err(std::io::Error::other("на том конце другое устройство"));
        }
        Ok(s)
    }

    fn nonce(dir: u8, n: u64) -> [u8; 12] {
        let mut x = [0u8; 12];
        x[0] = dir;
        x[4..].copy_from_slice(&n.to_le_bytes());
        x
    }

    pub fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
        let body = seal(&self.key, Self::nonce(self.send_dir, self.sent), data);
        self.sent += 1;
        self.stream.write_all(&(body.len() as u32).to_le_bytes())?;
        self.stream.write_all(&body)?;
        self.stream.flush()
    }

    pub fn recv(&mut self) -> std::io::Result<Vec<u8>> {
        let mut len = [0u8; 4];
        self.stream.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        if len > MAX_FRAME + 16 {
            return Err(std::io::Error::other("слишком большой кадр"));
        }
        let mut body = vec![0u8; len];
        self.stream.read_exact(&mut body)?;
        let plain = open(&self.key, Self::nonce(1 - self.send_dir, self.got), &body).ok_or_else(|| std::io::Error::other("кадр не расшифровался"))?;
        self.got += 1;
        Ok(plain)
    }
}

fn dial(addrs: &[String], port: u16, until: Instant) -> Option<TcpStream> {
    while Instant::now() < until {
        for a in addrs {
            if let Ok(sa) = format!("{a}:{port}").parse::<SocketAddr>()
                && let Ok(s) = TcpStream::connect_timeout(&sa, Duration::from_secs(2))
            {
                return Some(s);
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    None
}

fn accept(l: &TcpListener, until: Instant) -> Option<TcpStream> {
    l.set_nonblocking(true).ok()?;
    while Instant::now() < until {
        if let Ok((s, _)) = l.accept() {
            s.set_nonblocking(false).ok()?;
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    None
}

/// Соединиться напрямую. Звонит устройство с меньшим номером, второе ждёт; не вышло за
/// `step` — роли меняются (одно из устройств может быть за роутером, который не пускает входящие).
pub fn connect(key: &[u8; 32], me: &Note, peer: &Note, listener: &TcpListener, step: Duration) -> std::io::Result<Session> {
    let first_dialer = me.id < peer.id;
    for dialer in [first_dialer, !first_dialer] {
        let until = Instant::now() + step;
        let s = if dialer { dial(&peer.addrs, peer.port, until) } else { accept(listener, until) };
        if let Some(s) = s {
            return Session::start(s, key, dialer, &me.id, &peer.id);
        }
    }
    Err(std::io::Error::other("не удалось соединиться напрямую: устройства не видят друг друга (роутер не пускает входящие подключения)"))
}

/// Кошельки для передачи: (имя, байты зашифрованного файла).
pub fn pack(items: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut b = Vec::new();
    for (name, data) in items {
        b.extend_from_slice(&(name.len() as u16).to_le_bytes());
        b.extend_from_slice(name.as_bytes());
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(data);
    }
    b
}

pub fn unpack(mut b: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let n = usize::from(u16::from_le_bytes(b.get(..2)?.try_into().ok()?));
        let name = String::from_utf8(b.get(2..2 + n)?.to_vec()).ok()?;
        b = &b[2 + n..];
        let m = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
        out.push((name, b.get(4..4 + m)?.to_vec()));
        b = &b[4 + m..];
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_only_opens_with_same_words() {
        let (k, mb) = keys("a b c");
        let (k2, mb2) = keys("a b d");
        assert_ne!(mb, mb2);
        let n = Note { id: "01".into(), name: "ноут|1".into(), want: String::new(), port: 7, addrs: vec!["1.2.3.4".into(), "10.0.0.2".into()] };
        let sealed = n.seal(&k);
        let back = Note::open(&k, &sealed).unwrap();
        assert_eq!((back.name.as_str(), back.addrs.len(), back.port), ("ноут1", 2, 7));
        assert!(Note::open(&k2, &sealed).is_none());
    }

    #[test]
    fn two_devices_connect_and_exchange() {
        let (k, _) = keys("x");
        let la = TcpListener::bind("127.0.0.1:0").unwrap();
        let lb = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = Note { id: "aa".into(), name: "A".into(), want: "bb".into(), port: la.local_addr().unwrap().port(), addrs: vec!["127.0.0.1".into()] };
        let b = Note { id: "bb".into(), name: "B".into(), want: "aa".into(), port: lb.local_addr().unwrap().port(), addrs: vec!["127.0.0.1".into()] };
        let (a2, b2) = (a.clone(), b.clone());
        let t = std::thread::spawn(move || {
            let mut s = connect(&k, &b2, &a2, &lb, Duration::from_secs(5)).unwrap();
            s.send(&pack(&[("Основной".into(), vec![1, 2, 3])])).unwrap();
            s.recv().unwrap()
        });
        let mut s = connect(&k, &a, &b, &la, Duration::from_secs(5)).unwrap();
        let got = unpack(&s.recv().unwrap()).unwrap();
        s.send(&pack(&[])).unwrap();
        assert_eq!(got, vec![("Основной".to_string(), vec![1, 2, 3])]);
        assert!(unpack(&t.join().unwrap()).unwrap().is_empty());
        // Чужой ключ — соединение не проходит проверку.
        let (bad, _) = keys("y");
        let (a3, b3) = (a.clone(), b.clone());
        let t = std::thread::spawn(move || connect(&bad, &b3, &a3, &TcpListener::bind("127.0.0.1:0").unwrap(), Duration::from_secs(2)).is_err());
        assert!(connect(&k, &a, &b, &la, Duration::from_secs(2)).is_err());
        assert!(t.join().unwrap());
    }
}
