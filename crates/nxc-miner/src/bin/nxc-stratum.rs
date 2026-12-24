//! Мост к майнерам видеокарт (J-047): узел Cynix ↔ протокол пулов Ravencoin (stratum, режим
//! «STRATUM» kawpowminer). KawPoW Cynix совпадает с Ravencoin байт в байт (J-042), поэтому
//! kawpowminer, T-Rex, TeamRedMiner и др. майнят Cynix, подключившись к этому мосту.
//!
//! ```text
//! nxc-stratum --node host:port --address M1… [--listen 0.0.0.0:3333] [--net testnet]
//! майнер:     kawpowminer -P stratum+tcp://любое_имя@адрес_моста:3333
//! ```
//! Сообщения (JSON-строки):
//! - `mining.subscribe` → `[null, "<extranonce 4 hex>"]` — у каждого майнера свои старшие 16 бит nonce;
//! - `mining.authorize` → `true`, затем `mining.set_target` и `mining.notify`;
//! - `mining.notify`: `[job, "0x" header_hash, "0x" seed эпохи, "0x" цель, true, высота, "bits"]`;
//! - `mining.submit`: `[worker, job, "0x" nonce, "0x" header_hash, "0x" mix]` → проверка → блок узлу.
//!
//! header_hash = BLAKE3 заголовка без nonce и pow_extra (SPEC 3.2). Цель доли = цель блока
//! (мост — свой «соло-пул»: награда целиком на `--address`).
//! Высоты RandomX видеокарты не майнят; если блока RandomX нет 20 мин, мост просит у узла
//! запасной шаблон KawPoW (SPEC 3.2).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nxc_chain::{Block, Header};
use nxc_consensus::params::{MAINNET, REGTEST, TESTNET};
use nxc_crypto::wallet_keys::parse_address;
use nxc_miner::{compact, hex, unhex};
use nxc_p2p::proto::Msg;
use nxc_pow::{KawPow, kawpow};
use serde_json::{Value, json};

fn fail(msg: &str) -> ! {
    eprintln!("ошибка: {msg}");
    std::process::exit(1)
}

fn log(msg: &str) {
    println!("[{}] {msg}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0));
}

#[derive(Clone)]
struct Job {
    id: String,
    block: Block,
    header_hash: [u8; 32],
}

impl Job {
    fn notify(&self) -> Value {
        let h = &self.block.header;
        let seed = kawpow::epoch_seed(kawpow::epoch_of(h.height));
        json!({"id": null, "method": "mining.notify", "params": [
            self.id, format!("0x{}", hex(&self.header_hash)), format!("0x{}", hex(&seed)),
            format!("0x{}", hex(&h.target_kp)), true, h.height, format!("{:08x}", compact(&h.target_kp))
        ]})
    }
}

struct Bridge {
    jobs: Mutex<HashMap<String, Job>>,
    current: Mutex<Option<Job>>,
    clients: Mutex<HashMap<u64, TcpStream>>,
    node: Mutex<TcpStream>,
    kp: KawPow,
    next_client: AtomicU64,
}

fn send(w: &mut TcpStream, v: &Value) -> std::io::Result<()> {
    writeln!(w, "{v}")?;
    w.flush()
}

impl Bridge {
    fn broadcast(&self, v: &Value) {
        self.clients.lock().expect("майнеры").retain(|_, w| send(w, v).is_ok());
    }

    fn submit(&self, params: &[Value]) -> Result<u64, String> {
        let s = |i: usize| params.get(i).and_then(Value::as_str).ok_or("неполное решение");
        let job = self.jobs.lock().expect("задания").get(s(1)?).cloned().ok_or("задание устарело или уже решено")?;
        let nonce = u64::from_str_radix(s(2)?.trim_start_matches("0x"), 16).map_err(|_| "плохой nonce")?;
        let mix = unhex::<32>(s(4)?).ok_or("плохой mix")?;
        let header = Header { nonce, pow_extra: mix, ..job.block.header };
        if !self.kp.check(&header) {
            return Err("работа не сходится с целью".into());
        }
        let block = Block { header, txs: job.block.txs.clone() };
        // Задание решено: повторные решения на ту же высоту не нужны.
        if self.jobs.lock().expect("задания").remove(&job.id).is_none() {
            return Err("задание уже решено".into());
        }
        Msg::Block(block.encode()).write(&mut *self.node.lock().expect("узел")).map_err(|e| e.to_string())?;
        Ok(header.height)
    }

    fn serve(self: &Arc<Self>, stream: TcpStream) {
        let id = self.next_client.fetch_add(1, Ordering::Relaxed);
        let addr = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
        let Ok(mut w) = stream.try_clone() else { return };
        log(&format!("майнер {addr} подключился"));
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            let Ok(req) = serde_json::from_str::<Value>(&line) else { continue };
            let rid = req.get("id").cloned().unwrap_or(Value::Null);
            let params = req.get("params").and_then(Value::as_array).cloned().unwrap_or_default();
            let reply = match req.get("method").and_then(Value::as_str) {
                // Свои старшие 16 бит nonce у каждого майнера — не считают одно и то же.
                Some("mining.subscribe") => json!({"id": rid, "result": [null, format!("{:04x}", id & 0xffff)], "error": null}),
                Some("mining.authorize") => {
                    let _ = send(&mut w, &json!({"id": rid, "result": true, "error": null}));
                    if let Some(j) = self.current.lock().expect("задание").clone() {
                        let target = format!("0x{}", hex(&j.block.header.target_kp));
                        let _ = send(&mut w, &json!({"id": null, "method": "mining.set_target", "params": [target]}));
                        let _ = send(&mut w, &j.notify());
                    }
                    if let Ok(c) = w.try_clone() {
                        self.clients.lock().expect("майнеры").insert(id, c);
                    }
                    continue;
                }
                Some("mining.submit") => match self.submit(&params) {
                    Ok(h) => {
                        log(&format!("майнер {addr} нашёл блок {h} — отправлен узлу"));
                        json!({"id": rid, "result": true, "error": null})
                    }
                    Err(e) => json!({"id": rid, "result": false, "error": [20, e, null]}),
                },
                _ => json!({"id": rid, "result": null, "error": [20, "неизвестный метод", null]}),
            };
            if send(&mut w, &reply).is_err() {
                break;
            }
        }
        self.clients.lock().expect("майнеры").remove(&id);
        log(&format!("майнер {addr} отключился"));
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
    if let Some(text) = nxc_miner::not_launched(&p) {
        fail(&text);
    }
    let miner = parse_address(&need("--address")).unwrap_or_else(|| fail("адрес награды с ошибкой"));
    let node = TcpStream::connect(need("--node")).unwrap_or_else(|e| fail(&format!("узел недоступен: {e}")));
    let mut reader = BufReader::new(node.try_clone().unwrap_or_else(|e| fail(&e.to_string())));
    let mut asker = node.try_clone().unwrap_or_else(|e| fail(&e.to_string()));
    let bridge = Arc::new(Bridge {
        jobs: Mutex::new(HashMap::new()),
        current: Mutex::new(None),
        clients: Mutex::new(HashMap::new()),
        node: Mutex::new(node),
        kp: KawPow::default(),
        next_client: AtomicU64::new(1),
    });
    let listen = get("--listen").unwrap_or_else(|| "0.0.0.0:3333".into());
    let listener = TcpListener::bind(&listen).unwrap_or_else(|e| fail(&format!("не открыть {listen}: {e}")));
    log(&format!("мост stratum для видеокарт на {listen}, награда на {}", nxc_crypto::wallet_keys::address(&miner).to_uppercase()));
    {
        let b = bridge.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let b = b.clone();
                std::thread::spawn(move || b.serve(s));
            }
        });
    }
    let max_frame = p.max_block_bytes as u32 + 1_024;
    let (mut last_tip, mut counter) = ([0u8; 32], 0u64);
    let quit = get("--quit-after-secs").and_then(|v| v.parse::<u64>().ok());
    let started = std::time::Instant::now();
    loop {
        // Просим шаблон KawPoW: на очереди RandomX узел даст его только после запасного выхода.
        if let Err(e) = (Msg::GetTemplate { miner, algo: 1 }).write(&mut asker) {
            fail(&format!("узел пропал: {e}"));
        }
        let bytes = loop {
            match Msg::read(&mut reader, max_frame) {
                Ok(Msg::Template { block, .. }) => break block,
                Ok(_) => {}
                Err(e) => fail(&format!("узел пропал: {e}")),
            }
        };
        let block = Block::decode(&bytes, p.max_block_bytes as usize, p.max_memo_bytes as usize).unwrap_or_else(|e| fail(&format!("плохой шаблон: {e:?}")));
        if block.header.algo == 1 && block.header.prev_hash != last_tip {
            last_tip = block.header.prev_hash;
            counter += 1;
            let job = Job { id: format!("{counter:x}"), header_hash: KawPow::header_hash(&block.header), block };
            let mut jobs = bridge.jobs.lock().expect("задания");
            jobs.retain(|_, j| j.block.header.height + 2 >= job.block.header.height);
            jobs.insert(job.id.clone(), job.clone());
            drop(jobs);
            *bridge.current.lock().expect("задание") = Some(job.clone());
            bridge.broadcast(&json!({"id": null, "method": "mining.set_target", "params": [format!("0x{}", hex(&job.block.header.target_kp))]}));
            bridge.broadcast(&job.notify());
            log(&format!("задание {} для видеокарт: высота {}", job.id, job.block.header.height));
        }
        if quit.is_some_and(|q| started.elapsed().as_secs() >= q) {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}
