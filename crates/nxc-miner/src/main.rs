//! Майнер Cynix для процессора (SPEC 10, J-046). Приватных ключей нет — только адрес награды.
//!
//! ```text
//! nxc-miner --node host:port --address M1… [--threads 12] [--net testnet] [--socks 127.0.0.1:9050]
//!           [--quit-after-secs S]
//! ```
//! Раз в секунду берёт у узла шаблон блока; если вершина сменилась — все потоки переходят на
//! новый. Каждый поток перебирает свою часть nonce. RandomX — лёгкий режим (256 МБ на поток);
//! KawPoW — проверочный код на процессоре (видеокарты — через майнеры Ravencoin, J-046).
//!
//! `--stratum host:port` — подключиться не к узлу, а к мосту/пулу по протоколу видеокарт
//! (как kawpowminer, J-047): только KawPoW. Так мост проверяется без видеокарты.
//!
//! `--app --node host:port` — команды по строкам из окна: `start <адрес> [потоки]`, `stop`, `stats`
//! (docs/APP.md, J-050).

use std::io::BufReader;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nxc_chain::{Block, Header};
use nxc_consensus::params::{MAINNET, REGTEST, TESTNET};
use nxc_crypto::wallet_keys::parse_address;
use nxc_p2p::proto::{Msg, socks5_connect};
use nxc_pow::{KawPow, RandomX};

#[derive(Clone)]
struct Job {
    id: u64,
    block: Block,
    seed: [u8; 32],
}

fn fail(msg: &str) -> ! {
    eprintln!("ошибка: {msg}");
    std::process::exit(1)
}

/// Режим `--app`: stdout занят ответами окну, журнал — в stderr.
static APP: AtomicBool = AtomicBool::new(false);

fn log(msg: &str) {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if APP.load(Ordering::Relaxed) {
        eprintln!("[{t}] {msg}");
    } else {
        println!("[{t}] {msg}");
    }
}

struct Node {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    max_frame: u32,
}

impl Node {
    fn template(&mut self, miner: [u8; 32]) -> std::io::Result<([u8; 32], Vec<u8>)> {
        Msg::GetTemplate { miner, algo: 255 }.write(&mut self.writer)?;
        loop {
            if let Msg::Template { seed, block } = Msg::read(&mut self.reader, self.max_frame)? {
                return Ok((seed, block));
            }
        }
    }
}

/// Режим stratum: как kawpowminer (режим «STRATUM»), только KawPoW.
fn stratum(addr: &str, threads: u64, quit: Option<u64>) {
    use serde_json::{Value, json};
    use std::io::{BufRead, Write};
    let s = TcpStream::connect(addr).unwrap_or_else(|e| fail(&format!("мост недоступен: {e}")));
    let w = Arc::new(Mutex::new(s.try_clone().unwrap_or_else(|e| fail(&e.to_string()))));
    let send = |v: Value| {
        let mut g = w.lock().expect("мост");
        let _ = writeln!(g, "{v}");
    };
    send(json!({"id": 1, "method": "mining.subscribe", "params": ["nxc-miner"]}));
    send(json!({"id": 2, "method": "mining.authorize", "params": ["nxc", "x"]}));
    // Задание: (номер, header_hash, высота, цель, поколение).
    type SJob = (String, [u8; 32], u64, [u8; 32], u64);
    let job: Arc<Mutex<Option<SJob>>> = Arc::new(Mutex::new(None));
    let gen_ = Arc::new(AtomicU64::new(0));
    let (hashes, accepted) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let extranonce = Arc::new(AtomicU64::new(0));
    let kp = KawPow::default();
    for t in 0..threads {
        let (job, gen_, hashes, w, kp, extranonce) = (job.clone(), gen_.clone(), hashes.clone(), w.clone(), kp.clone(), extranonce.clone());
        std::thread::spawn(move || loop {
            let Some((id, hh, height, target, g)) = job.lock().expect("задание").clone() else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let e = kp.epoch(height);
            let mut nonce = (extranonce.load(Ordering::Relaxed) << 48) | (t << 40);
            while gen_.load(Ordering::Relaxed) == g {
                let (mix, fin) = nxc_pow::kawpow::hash(&e, height, &hh, nonce);
                hashes.fetch_add(1, Ordering::Relaxed);
                if nxc_pow::meets_target(&fin, &target) {
                    let v = json!({"id": 4, "method": "mining.submit", "params": ["nxc", id, format!("0x{nonce:016x}"), format!("0x{}", nxc_miner::hex(&hh)), format!("0x{}", nxc_miner::hex(&mix))]});
                    let _ = writeln!(w.lock().expect("мост"), "{v}");
                    while gen_.load(Ordering::Relaxed) == g {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
                nonce = nonce.wrapping_add(1);
            }
        });
    }
    let started = Instant::now();
    let reader = std::io::BufReader::new(s);
    let (acc2, h2) = (accepted.clone(), hashes.clone());
    std::thread::spawn(move || {
        for line in reader.lines() {
            let Ok(v) = serde_json::from_str::<Value>(&line.unwrap_or_default()) else { break };
            let p = v.get("params").and_then(Value::as_array).cloned().unwrap_or_default();
            let st = |i: usize| p.get(i).and_then(Value::as_str).unwrap_or("").to_string();
            match v.get("method").and_then(Value::as_str) {
                Some("mining.notify") => {
                    let (Some(hh), Some(target)) = (nxc_miner::unhex::<32>(&st(1)), nxc_miner::unhex::<32>(&st(3))) else { continue };
                    let height = p.get(5).and_then(Value::as_u64).unwrap_or(0);
                    let g = gen_.load(Ordering::Relaxed) + 1;
                    *job.lock().expect("задание") = Some((st(0), hh, height, target, g));
                    gen_.store(g, Ordering::Relaxed);
                    log(&format!("задание {} от моста: высота {height}", st(0)));
                }
                Some(_) => {}
                None if v.get("id") == Some(&json!(1)) => {
                    let en = v["result"].get(1).and_then(Value::as_str).unwrap_or("0");
                    extranonce.store(u64::from_str_radix(en, 16).unwrap_or(0), Ordering::Relaxed);
                }
                None if v.get("id") == Some(&json!(4)) => {
                    if v["result"] == json!(true) {
                        acc2.fetch_add(1, Ordering::Relaxed);
                        log("решение принято мостом");
                    } else {
                        log(&format!("решение отклонено: {}", v["error"]));
                    }
                }
                None => {}
            }
        }
    });
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if quit.is_some_and(|q| started.elapsed().as_secs() >= q) {
            let h = h2.load(Ordering::Relaxed);
            log(&format!("итог stratum: {} хеш/с, принято решений {}", h * 1_000 / started.elapsed().as_millis().max(1) as u64, accepted.load(Ordering::Relaxed)));
            return;
        }
    }
}

/// Счётчики майнинга; общие для потоков и команды `stats`.
#[derive(Default)]
struct Stats {
    hashes: AtomicU64,
    found: AtomicU64,
    /// Скорость за последние ~10 с, хеш/с.
    rate: AtomicU64,
    height: AtomicU64,
    algo: AtomicU64,
    threads: AtomicU64,
    /// Остановить майнинг (команда `stop`).
    stop: AtomicBool,
}

/// Идущий майнинг в режиме `--app`: счётчики, поток, последняя ошибка, время старта.
type Run = (Arc<Stats>, std::thread::JoinHandle<()>, Arc<Mutex<String>>, Instant);

/// Майнинг до `stop` (или `quit` секунд). Ошибка — текст: узел пропал, плохой шаблон.
fn mine(p: &nxc_consensus::Params, node_addr: &str, socks: Option<&str>, miner: [u8; 32], threads: u64, st: &Arc<Stats>, quit: Option<u64>) -> Result<(), String> {
    let stream = match socks {
        Some(proxy) => {
            let (host, port) = node_addr.rsplit_once(':').ok_or("адрес узла без порта")?;
            socks5_connect(proxy, host, port.parse().map_err(|_| "плохой порт")?)
        }
        None => TcpStream::connect(node_addr),
    }
    .map_err(|e| format!("узел недоступен: {e}"))?;
    let writer = stream.try_clone().map_err(|e| e.to_string())?;
    let mut node = Node { reader: BufReader::new(stream), writer: writer.try_clone().map_err(|e| e.to_string())?, max_frame: p.max_block_bytes as u32 + 1_024 };
    let submit = Arc::new(Mutex::new(writer));

    let job: Arc<Mutex<Option<Job>>> = Arc::new(Mutex::new(None));
    let job_id = Arc::new(AtomicU64::new(0));
    // Задание, решение которого уже отправлено: второй поток с решением того же блока молчит.
    let solved = Arc::new(AtomicU64::new(0));
    let kp = KawPow::default(); // кэш эпохи общий для всех потоков
    st.threads.store(threads, Ordering::Relaxed);
    log(&format!("майнер: {threads} потоков, награда на {}", nxc_crypto::wallet_keys::address(&miner).to_uppercase()));

    let mut workers = Vec::new();
    for t in 0..threads {
        let (job, job_id, st, submit, kp, solved) = (job.clone(), job_id.clone(), st.clone(), submit.clone(), kp.clone(), solved.clone());
        workers.push(std::thread::spawn(move || {
            let rx = RandomX::new(); // своя машина RandomX на поток
            while !st.stop.load(Ordering::Relaxed) {
                let Some(j) = job.lock().expect("задание").clone() else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                // Своя часть nonce у каждого потока — потоки не считают одно и то же.
                let mut h = Header { nonce: t << 48, ..j.block.header };
                while job_id.load(Ordering::Relaxed) == j.id && !st.stop.load(Ordering::Relaxed) {
                    let res = if h.algo == 0 { rx.mine(&h, &j.seed, 8) } else { kp.mine(&h, 8) };
                    st.hashes.fetch_add(8, Ordering::Relaxed);
                    if let Some(win) = res {
                        if solved.swap(j.id, Ordering::Relaxed) == j.id {
                            break; // этот блок уже решил другой поток
                        }
                        let block = Block { header: win, txs: j.block.txs.clone() };
                        let _ = Msg::Block(block.encode()).write(&mut *submit.lock().expect("узел"));
                        st.found.fetch_add(1, Ordering::Relaxed);
                        let algo = if win.algo == 0 { "RandomX" } else { "KawPoW" };
                        log(&format!("найден блок {} ({algo}), отправлен узлу", win.height));
                        break;
                    }
                    h.nonce = h.nonce.wrapping_add(8);
                }
                while job_id.load(Ordering::Relaxed) == j.id && !st.stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20)); // ждём новый шаблон
                }
            }
        }));
    }

    let (started, mut last_report, mut last_rate, mut last_tip) = (Instant::now(), Instant::now(), Instant::now(), [0u8; 32]);
    let mut last_hashes = 0;
    let result = loop {
        if st.stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        let (seed, bytes) = match node.template(miner) {
            Ok(x) => x,
            Err(e) => break Err(format!("узел пропал: {e}")),
        };
        let block = match Block::decode(&bytes, p.max_block_bytes as usize, p.max_memo_bytes as usize) {
            Ok(b) => b,
            Err(e) => break Err(format!("плохой шаблон: {e:?}")),
        };
        if block.header.prev_hash != last_tip {
            last_tip = block.header.prev_hash;
            st.height.store(block.header.height, Ordering::Relaxed);
            st.algo.store(u64::from(block.header.algo), Ordering::Relaxed);
            let id = job_id.load(Ordering::Relaxed) + 1;
            *job.lock().expect("задание") = Some(Job { id, block, seed });
            job_id.store(id, Ordering::Relaxed);
        }
        if last_rate.elapsed() >= Duration::from_secs(2) {
            let h = st.hashes.load(Ordering::Relaxed);
            st.rate.store((h - last_hashes) * 1_000 / last_rate.elapsed().as_millis().max(1) as u64, Ordering::Relaxed);
            (last_rate, last_hashes) = (Instant::now(), h);
        }
        if last_report.elapsed() >= Duration::from_secs(10) {
            log(&format!("скорость {} хеш/с, найдено блоков {}", st.rate.load(Ordering::Relaxed), st.found.load(Ordering::Relaxed)));
            last_report = Instant::now();
        }
        if quit.is_some_and(|q| started.elapsed().as_secs() >= q) {
            let h = st.hashes.load(Ordering::Relaxed);
            log(&format!("итог: {} хеш/с в среднем, найдено блоков {}", h * 1_000 / started.elapsed().as_millis().max(1) as u64, st.found.load(Ordering::Relaxed)));
            break Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    st.stop.store(true, Ordering::Relaxed);
    for w in workers {
        let _ = w.join();
    }
    result
}

/// Режим `--app`: майнинг включается и выключается командами, процесс живёт дальше.
fn app(p: nxc_consensus::Params, node_addr: String, socks: Option<String>) {
    use nxc_p2p::app::{Reply, serve};
    APP.store(true, Ordering::Relaxed);
    let all = std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
    // Текущий запуск: флаг остановки, счётчики, поток, последняя ошибка.
    let mut run: Option<Run> = None;
    let stdin = std::io::stdin();
    serve("nxc-miner", &["start <адрес> [потоки]", "stop", "stats"], stdin.lock(), std::io::stdout(), |r| {
        let running = run.as_ref().is_some_and(|x| !x.1.is_finished());
        Some(match r.cmd.as_str() {
            "start" if running => Reply::err("already_running", "майнинг уже идёт — сначала stop"),
            "start" => {
                let Some(miner) = r.arg(0).and_then(parse_address) else {
                    return Some(Reply::err("bad_address", "нужен адрес награды (M1…)"));
                };
                if let Some(text) = nxc_miner::not_launched(&p) {
                    return Some(Reply::err("not_launched", &text));
                }
                let threads = match r.arg(1) {
                    None => all,
                    Some(t) => match t.parse::<u64>() {
                        Ok(n) if (1..=all).contains(&n) => n,
                        _ => return Some(Reply::err("bad_threads", &format!("потоков от 1 до {all}"))),
                    },
                };
                let (st, err) = (Arc::new(Stats::default()), Arc::new(Mutex::new(String::new())));
                let (p2, node2, socks2, st2, err2) = (p.clone(), node_addr.clone(), socks.clone(), st.clone(), err.clone());
                let h = std::thread::spawn(move || {
                    if let Err(e) = mine(&p2, &node2, socks2.as_deref(), miner, threads, &st2, None) {
                        log(&e);
                        *err2.lock().expect("ошибка") = e;
                    }
                });
                run = Some((st, h, err, Instant::now()));
                Reply::ok().num("threads", threads)
            }
            "stop" => match run.take() {
                Some((st, h, _, _)) => {
                    st.stop.store(true, Ordering::Relaxed);
                    let _ = h.join();
                    Reply::ok().num("blocks_found", st.found.load(Ordering::Relaxed))
                }
                None => Reply::ok(),
            },
            "stats" => match &run {
                Some((st, _, err, t0)) => Reply::ok()
                    .bool("running", running)
                    .num("hashrate", st.rate.load(Ordering::Relaxed))
                    .num("hashes", st.hashes.load(Ordering::Relaxed))
                    .num("blocks_found", st.found.load(Ordering::Relaxed))
                    .num("height", st.height.load(Ordering::Relaxed))
                    .str("algo", if st.algo.load(Ordering::Relaxed) == 0 { "RandomX" } else { "KawPoW" })
                    .num("threads", st.threads.load(Ordering::Relaxed))
                    .num("seconds", t0.elapsed().as_secs())
                    .num("max_threads", all)
                    .str("error", &err.lock().expect("ошибка")),
                None => Reply::ok().bool("running", false).num("max_threads", all),
            },
            _ => return None,
        })
    });
    if let Some((st, h, _, _)) = run {
        st.stop.store(true, Ordering::Relaxed);
        let _ = h.join();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let need = |name: &str| get(name).unwrap_or_else(|| fail(&format!("нужен {name}")));
    let p = match get("--net").as_deref() {
        Some("mainnet") => MAINNET.clone(),
        Some("regtest") => REGTEST.clone(),
        _ => TESTNET.clone(),
    };
    let threads: u64 = get("--threads").and_then(|v| v.parse().ok()).unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get() as u64));
    if let Some(addr) = get("--stratum") {
        stratum(&addr, threads, get("--quit-after-secs").and_then(|v| v.parse().ok()));
        return;
    }
    if args.iter().any(|a| a == "--app") {
        app(p, need("--node"), get("--socks"));
        return;
    }
    let miner = parse_address(&need("--address")).unwrap_or_else(|| fail("адрес награды с ошибкой"));
    if let Some(text) = nxc_miner::not_launched(&p) {
        fail(&text);
    }
    let quit = get("--quit-after-secs").and_then(|v| v.parse::<u64>().ok());
    let st = Arc::new(Stats::default());
    if let Err(e) = mine(&p, &need("--node"), get("--socks").as_deref(), miner, threads, &st, quit) {
        fail(&e);
    }
}
