//! Шлюз сайта (J-140, docs/WEB.md): браузер не умеет TCP, поэтому кадры общения с узлом (SPEC 7)
//! приходят сюда по HTTP и уходят узлу как есть. Ключей и паролей шлюз не видит: подпись — в браузере.
//!
//! ```text
//! nxc-web --node 127.0.0.1:9333 [--listen 127.0.0.1:8080] [--net testnet] [--site папка] [--behind-proxy]
//! ```
//! `POST /rpc` — один кадр запроса, в ответе кадры узла. `GET /api/…` — блоки, переводы и адреса
//! для сайта с блоками (`explorer.rs`). `--site` — раздавать и сами страницы
//! (для проверки у себя; на настоящем сайте они лежат на GitHub).
//! `--gifts файл` — запись на подарок к запуску (`gift.rs`), только для тестовой сети.
//! `--raffle файл` — розыгрыш (`raffle.rs`): рядом с файлом лежит и сид, их нельзя терять и показывать.
//! `--raffle-skip адрес` — записи этого кошелька не участвуют (кошелёк автора, J-160).
//! `--behind-proxy` — перед шлюзом стоит HTTPS-посредник (Caddy): адрес человека брать из его
//! заголовка `X-Forwarded-For`. Без посредника не включать: заголовок может написать кто угодно.

mod explorer;
mod gift;
mod raffle;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nxc_consensus::Params;
use nxc_consensus::params::{MAINNET, REGTEST, TESTNET};
use nxc_p2p::proto::Msg;
use nxc_p2p::{RateLimit, Verdict};

const BLOCK: u8 = 2;
const PONG: u8 = 5;
/// Виды сообщений, нужные кошельку: блок (свой лёгкий), транзакция, счёт, заготовка, рынок, история,
/// подписи, заявки, сейфы, замки. Остальное (адреса узлов, цепь целиком) через сайт не ходит.
const ALLOWED: [u8; 11] = [BLOCK, 3, 8, 11, 16, 18, 26, 27, 29, 30, 33];
/// Что узел шлёт сам всем подряд: приветствие, новые блоки, проверка связи, просьбы об адресах.
const NOISE: [u8; 5] = [0, BLOCK, 4, 20, 21];

const MAX_CLIENTS: usize = 64;
const MAX_HEAD: usize = 8 * 1_024;
const REQUEST_TIME: Duration = Duration::from_secs(20);
const NODE_TIME: Duration = Duration::from_secs(15);
/// Дольше соединение без дела не держим: узел шлёт в него новые блоки, а читать их некому.
const IDLE: Duration = Duration::from_secs(10);

struct NodeConn {
    s: TcpStream,
    limit: RateLimit,
    used: Instant,
}

struct Gate {
    p: Params,
    node: String,
    site: HashMap<String, Vec<u8>>,
    behind_proxy: bool,
    explorer: explorer::Explorer,
    gifts: Option<gift::Gifts>,
    raffle: Option<raffle::Raffle>,
    free: Mutex<Vec<NodeConn>>,
    ips: Mutex<HashMap<IpAddr, (RateLimit, Instant)>>,
    started: Instant,
    pings: AtomicU64,
}

impl Gate {
    fn ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn max_frame(&self) -> usize {
        self.p.max_block_bytes as usize + 1_024
    }

    /// Частота с одного адреса — по тому же правилу, что у узла для соседей (SPEC 7).
    fn ip_ok(&self, ip: IpAddr) -> bool {
        let now = self.ms();
        let mut m = self.ips.lock().expect("адреса");
        let e = m.entry(ip).or_insert_with(|| (RateLimit::new(&self.p, now), Instant::now()));
        e.1 = Instant::now();
        e.0.on_message(&self.p, now) == Verdict::Accept
    }

    fn cleanup(&self) {
        self.explorer.cleanup();
        if let Some(r) = &self.raffle {
            r.update(|k| self.explorer.locks(k));
        }
        self.free.lock().expect("соединения").retain(|c| c.used.elapsed() < IDLE);
        self.ips.lock().expect("адреса").retain(|_, (_, at)| at.elapsed() < Duration::from_secs(60));
    }

    fn take(&self) -> io::Result<NodeConn> {
        while let Some(mut c) = self.free.lock().expect("соединения").pop() {
            // Запрос и проверка связи — два сообщения для ограничителя узла.
            let room = (0..2).all(|_| c.limit.on_message(&self.p, self.ms()) == Verdict::Accept);
            if room && c.used.elapsed() < IDLE && alive(&c.s) {
                return Ok(c);
            }
        }
        let s = TcpStream::connect(&self.node)?;
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(NODE_TIME))?;
        s.set_write_timeout(Some(NODE_TIME))?;
        Ok(NodeConn { s, limit: RateLimit::new(&self.p, self.ms()), used: Instant::now() })
    }

    /// Кадр узлу и следом `Ping`: узел отвечает по порядку, поэтому всё до его `Pong` — ответ на кадр.
    fn ask(&self, frame: &[u8]) -> io::Result<Vec<u8>> {
        let mut c = self.take()?;
        let ping = self.pings.fetch_add(1, Ordering::Relaxed);
        c.s.write_all(frame)?;
        Msg::Ping(ping).write(&mut c.s)?;
        let (mut out, until) = (Vec::new(), Instant::now() + NODE_TIME);
        loop {
            if Instant::now() > until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let f = read_frame(&mut c.s, self.max_frame())?;
            match f[4] {
                PONG if f[5..] == ping.to_le_bytes() => break,
                PONG => {}
                k if NOISE.contains(&k) => {}
                _ => out.extend_from_slice(&f),
            }
            if out.len() > 4 * self.max_frame() {
                return Err(io::Error::other("слишком длинный ответ"));
            }
        }
        c.used = Instant::now();
        self.free.lock().expect("соединения").push(c);
        Ok(out)
    }

    fn rpc(&self, body: &[u8]) -> (u16, Vec<u8>) {
        let Some((len, rest)) = body.split_first_chunk::<4>() else { return (400, Vec::new()) };
        if rest.is_empty() || u32::from_le_bytes(*len) as usize != rest.len() || !ALLOWED.contains(&rest[0]) {
            return (400, Vec::new());
        }
        match self.ask(body) {
            Ok(v) => (200, v),
            // Блок опоздал: узел рвёт связь. Для кошелька это не ошибка — он проверит счёт и попробует снова.
            Err(e) if rest[0] == BLOCK && matches!(e.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionAborted) => (200, Vec::new()),
            Err(e) => {
                eprintln!("узел не ответил: {e}");
                (502, Vec::new())
            }
        }
    }

    fn serve(&self, mut s: TcpStream) -> io::Result<()> {
        let peer = s.peer_addr()?.ip();
        s.set_write_timeout(Some(REQUEST_TIME))?;
        let Some(Request { method, path, body, forwarded }) = read_request(&mut s, self.max_frame())? else { return answer(&mut s, 400, "text/plain", &[], false) };
        let ip = forwarded.filter(|_| self.behind_proxy).unwrap_or(peer);
        match (method.as_str(), path.as_str()) {
            ("OPTIONS", _) => answer(&mut s, 204, "text/plain", &[], false),
            (_, _) if !self.ip_ok(ip) => answer(&mut s, 429, "text/plain", &[], false),
            ("POST", "/rpc") => {
                let (code, out) = self.rpc(&body);
                answer(&mut s, code, "application/octet-stream", &out, false)
            }
            ("POST", "/api/gift") => {
                let r = match &self.gifts {
                    Some(g) => g.join(std::str::from_utf8(&body).unwrap_or(""), ip, |k| self.explorer.activity(k)),
                    None => nxc_p2p::app::Reply::err("gift_closed", "акции нет"),
                };
                answer(&mut s, 200, mime("x.json"), r.line(None).as_bytes(), false)
            }
            ("GET" | "HEAD", _) => {
                let (name, query) = path.split_once('?').unwrap_or((&path, ""));
                let name = name.trim_start_matches('/');
                if let (Some(g), Some(who)) = (&self.gifts, name.strip_prefix("api/gift")) {
                    let r = g.status(nxc_crypto::wallet_keys::parse_address(who.trim_start_matches('/')), |k| self.explorer.activity(k));
                    return answer(&mut s, 200, mime("x.json"), r.line(None).as_bytes(), method == "HEAD");
                }
                if let (Some(r), "api/raffle") = (&self.raffle, name) {
                    return answer(&mut s, 200, mime("x.json"), r.status().line(None).as_bytes(), method == "HEAD");
                }
                if let Some(what) = name.strip_prefix("api/") {
                    let n = query.split_once('=').and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
                    let (code, out) = self.explorer.answer(what, n);
                    return answer(&mut s, code, mime("x.json"), out.as_bytes(), method == "HEAD");
                }
                let name = if name.is_empty() || name.ends_with('/') { format!("{name}index.html") } else { name.into() };
                match self.site.get(&name) {
                    Some(b) => answer(&mut s, 200, mime(&name), b, method == "HEAD"),
                    None => answer(&mut s, 404, "text/plain", b"404", false),
                }
            }
            _ => answer(&mut s, 405, "text/plain", &[], false),
        }
    }
}

/// Узел не закрыл соединение, пока оно лежало без дела.
fn alive(s: &TcpStream) -> bool {
    if s.set_nonblocking(true).is_err() {
        return false;
    }
    let open = match s.peek(&mut [0]) {
        Ok(n) => n > 0,
        Err(e) => e.kind() == io::ErrorKind::WouldBlock,
    };
    s.set_nonblocking(false).is_ok() && open
}

/// Кадр целиком: длина (4 байта), вид, тело.
fn read_frame(r: &mut impl Read, max: usize) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    r.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if n == 0 || n > max {
        return Err(io::Error::other("неверная длина кадра"));
    }
    let mut f = vec![0; 4 + n];
    f[..4].copy_from_slice(&len);
    r.read_exact(&mut f[4..])?;
    Ok(f)
}

struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
    /// Последний адрес из `X-Forwarded-For`: его дописал сам посредник, остальное мог прислать кто угодно.
    forwarded: Option<IpAddr>,
}

/// Запрос HTTP. `None` — неразборчиво или слишком длинно.
fn read_request(s: &mut TcpStream, max_body: usize) -> io::Result<Option<Request>> {
    let until = Instant::now() + REQUEST_TIME;
    let mut buf = Vec::new();
    let mut part = [0; 8 * 1_024];
    // Общий срок на запрос: по байту в секунду место занимать нельзя.
    let mut more = |buf: &mut Vec<u8>| -> io::Result<bool> {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        s.set_read_timeout(Some(left))?;
        let n = s.read(&mut part)?;
        buf.extend_from_slice(&part[..n]);
        Ok(n > 0)
    };
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD || !more(&mut buf)? {
            return Ok(None);
        }
    };
    let Ok(head) = std::str::from_utf8(&buf[..head_end]) else { return Ok(None) };
    let mut lines = head.split("\r\n");
    let header = |name: &str| head.split("\r\n").skip(1).filter_map(|l| l.split_once(':')).filter(|(k, _)| k.eq_ignore_ascii_case(name)).last().map(|(_, v)| v.trim());
    let forwarded = header("x-forwarded-for").and_then(|v| v.rsplit(',').next()?.trim().parse().ok());
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(path)) = (first.next().map(String::from), first.next().map(String::from)) else { return Ok(None) };
    let len = header("content-length").map_or(Ok(0), str::parse::<usize>);
    let Ok(len) = len else { return Ok(None) };
    if len > max_body {
        return Ok(None);
    }
    let mut body = buf.split_off(head_end + 4);
    while body.len() < len {
        if !more(&mut body)? {
            return Ok(None);
        }
    }
    body.truncate(len);
    Ok(Some(Request { method, path, body, forwarded }))
}

fn answer(s: &mut TcpStream, code: u16, kind: &str, body: &[u8], head_only: bool) -> io::Result<()> {
    // Данные цепи открыты всем, входа по cookie нет — поэтому спрашивать может любая страница.
    write!(
        s,
        "HTTP/1.1 {code} -\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: POST\r\nAccess-Control-Allow-Headers: Content-Type\r\n\r\n",
        body.len()
    )?;
    if !head_only {
        s.write_all(body)?;
    }
    s.flush()
}

fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "webmanifest") => "application/json",
        Some("wasm") => "application/wasm",
        Some("png") => "image/png",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// Все файлы папки — в память при запуске: по запросу с диска ничего не читается.
fn load_site(dir: &std::path::Path, prefix: &str, out: &mut HashMap<String, Vec<u8>>) -> io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let name = format!("{prefix}{}", e.file_name().to_string_lossy());
        if e.file_type()?.is_dir() {
            load_site(&e.path(), &format!("{name}/"), out)?;
        } else {
            out.insert(name, std::fs::read(e.path())?);
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let get = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    let p = match get("--net").as_deref() {
        Some("mainnet") => MAINNET.clone(),
        Some("regtest") => REGTEST.clone(),
        _ => TESTNET.clone(),
    };
    let fail = |m: String| -> ! {
        eprintln!("ошибка: {m}");
        std::process::exit(1)
    };
    let Some(node) = get("--node") else { fail("нужен --node адрес:порт".into()) };
    let mut site = HashMap::new();
    if let Some(d) = get("--site") {
        load_site(d.as_ref(), "", &mut site).unwrap_or_else(|e| fail(format!("папка сайта {d}: {e}")));
    }
    let gifts = get("--gifts").map(|f| gift::Gifts::open(f).unwrap_or_else(|e| fail(e)));
    if gifts.is_some() && p.name != TESTNET.name {
        fail("--gifts — только для тестовой сети".into());
    }
    let raffle = get("--raffle").map(|f| {
        // Для пробной сети час розыгрыша можно назначить свой; в тестовой он вписан в правила.
        let until = get("--raffle-until").filter(|_| p.name == REGTEST.name).and_then(|v| v.parse().ok());
        let skip = get("--raffle-skip").map(|a| nxc_crypto::wallet_keys::parse_address(&a).unwrap_or_else(|| fail("--raffle-skip: это не адрес".into())));
        raffle::Raffle::open(f, until.unwrap_or(nxc_consensus::params::RAFFLE_UNTIL), skip).unwrap_or_else(|e| fail(e))
    });
    if raffle.is_some() && p.name == MAINNET.name {
        fail("--raffle — не для основной сети".into());
    }
    let listen = get("--listen").unwrap_or_else(|| "127.0.0.1:8080".into());
    let l = TcpListener::bind(&listen).unwrap_or_else(|e| fail(format!("{listen}: {e}")));
    println!("шлюз: http://{} → узел {node}", l.local_addr().map_or(listen, |a| a.to_string()));
    run(l, Arc::new(Gate::new(p, node, site, args.iter().any(|a| a == "--behind-proxy"), gifts, raffle)));
}

impl Gate {
    fn new(p: Params, node: String, site: HashMap<String, Vec<u8>>, behind_proxy: bool, gifts: Option<gift::Gifts>, raffle: Option<raffle::Raffle>) -> Self {
        let explorer = explorer::Explorer::new(p.clone(), node.clone());
        Self { p, node, explorer, gifts, raffle, site, behind_proxy, free: Mutex::default(), ips: Mutex::default(), started: Instant::now(), pings: AtomicU64::new(1) }
    }
}

fn run(l: TcpListener, g: Arc<Gate>) {
    let g2 = g.clone();
    std::thread::spawn(move || {
        loop {
            g2.cleanup();
            std::thread::sleep(Duration::from_secs(5));
        }
    });
    let g3 = g.clone();
    std::thread::spawn(move || g3.explorer.follow());
    let busy = Arc::new(AtomicUsize::new(0));
    for s in l.incoming().flatten() {
        if busy.fetch_add(1, Ordering::Relaxed) >= MAX_CLIENTS {
            busy.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let (g, busy) = (g.clone(), busy.clone());
        std::thread::spawn(move || {
            let _ = g.serve(s);
            busy.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(addr: std::net::SocketAddr, req: &[u8]) -> (String, Vec<u8>) {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(req).unwrap();
        let mut b = Vec::new();
        s.read_to_end(&mut b).unwrap();
        let i = b.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8_lossy(&b[..i]).into_owned(), b[i + 4..].to_vec())
    }

    fn post(m: &Msg) -> Vec<u8> {
        let mut f = Vec::new();
        m.write(&mut f).unwrap();
        [format!("POST /rpc HTTP/1.1\r\ncontent-length: {}\r\n\r\n", f.len()).as_bytes(), &f].concat()
    }

    /// Ответ узла доходит без чужих сообщений, запрещённое и лишнее не доходит до узла,
    /// опоздавший блок — не ошибка, частые запросы останавливаются.
    #[test]
    fn frames_pass_and_limits_hold() {
        let node = TcpListener::bind("127.0.0.1:0").unwrap();
        let node_addr = node.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for mut s in node.incoming().flatten() {
                std::thread::spawn(move || {
                    Msg::Ping(1).write(&mut s).unwrap();
                    while let Ok(m) = Msg::read(&mut s, 2_000_000) {
                        match m {
                            Msg::Ping(n) => Msg::Pong(n).write(&mut s).unwrap(),
                            Msg::Block(_) => return, // так узел отвечает на неподходящий блок
                            Msg::GetOffers => {
                                Msg::Block(vec![7; 100]).write(&mut s).unwrap();
                                Msg::Offers(vec![vec![9; 40]]).write(&mut s).unwrap();
                            }
                            m => panic!("узел не должен был это получить: {m:?}"),
                        }
                    }
                });
            }
        });
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = l.local_addr().unwrap();
        let site = HashMap::from([("index.html".to_string(), b"hi".to_vec())]);
        std::thread::spawn(move || run(l, Arc::new(Gate::new(REGTEST.clone(), node_addr, site, true, None, None))));

        for _ in 0..3 {
            let (head, body) = http(a, &post(&Msg::GetOffers));
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            let mut want = Vec::new();
            Msg::Offers(vec![vec![9; 40]]).write(&mut want).unwrap();
            assert_eq!(body, want);
        }
        let (head, body) = http(a, &post(&Msg::Block(vec![1; 50])));
        assert!(head.starts_with("HTTP/1.1 200") && body.is_empty(), "{head}");
        assert!(http(a, &post(&Msg::GetAddrs)).0.starts_with("HTTP/1.1 400"));
        assert!(http(a, b"POST /rpc HTTP/1.1\r\ncontent-length: 99999999\r\n\r\n").0.starts_with("HTTP/1.1 400"));
        // Два кадра в одном запросе — обход ограничения частоты.
        let mut two = Vec::new();
        Msg::GetOffers.write(&mut two).unwrap();
        Msg::GetOffers.write(&mut two).unwrap();
        let req = [format!("POST /rpc HTTP/1.1\r\ncontent-length: {}\r\n\r\n", two.len()).as_bytes(), &two].concat();
        assert!(http(a, &req).0.starts_with("HTTP/1.1 400"));
        assert_eq!(http(a, b"GET / HTTP/1.1\r\n\r\n").1, b"hi");
        assert!(http(a, b"GET /../Cargo.toml HTTP/1.1\r\n\r\n").0.starts_with("HTTP/1.1 404"));
        let tries = REGTEST.msg_burst * 3;
        assert!((0..tries).any(|_| http(a, b"GET / HTTP/1.1\r\n\r\n").0.starts_with("HTTP/1.1 429")), "частые запросы не остановлены");
        // Другой человек за тем же посредником не страдает; подделанное начало заголовка не помогает.
        assert!(http(a, b"GET / HTTP/1.1\r\nX-Forwarded-For: 127.0.0.1, 5.5.5.5\r\n\r\n").0.starts_with("HTTP/1.1 200"));
        assert!((0..tries).any(|i| http(a, format!("GET / HTTP/1.1\r\nX-Forwarded-For: 9.9.{}.{}, 6.6.6.6\r\n\r\n", i / 250, i % 250).as_bytes()).0.starts_with("HTTP/1.1 429")));
    }
}
