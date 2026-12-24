//! Майнер на странице (J-142, docs/WEB.md): перебирает KawPoW тем же кодом, что программа. Знает только
//! адрес награды — ключей кошелька здесь нет. Связь с узлом и потоки — `web/mine/`.

use nxc_chain::{Block, Header};
use nxc_consensus::Params;
use nxc_consensus::params::{MAINNET, REGTEST, TESTNET};
use nxc_crypto::wallet_keys::parse_address;
use nxc_p2p::app::{Reply, hex};
use nxc_p2p::proto::Msg;
use nxc_pow::KawPow;
use wasm_bindgen::prelude::*;

const KAWPOW: u8 = 1;

fn params(net: &str) -> Params {
    match net {
        "mainnet" => MAINNET.clone(),
        "regtest" => REGTEST.clone(),
        _ => TESTNET.clone(),
    }
}

fn frame(m: &Msg) -> Vec<u8> {
    let mut b = Vec::new();
    let _ = m.write(&mut b); // запись в память не ошибается
    b
}

fn template(p: &Params, reply: &[u8]) -> Option<Block> {
    match Msg::read(&mut &reply[..], p.max_block_bytes as u32 + 1_024).ok()? {
        Msg::Template { block, .. } => Block::decode(&block, p.max_block_bytes as usize, p.max_memo_bytes as usize).ok(),
        _ => None,
    }
}

/// Запрос заготовки блока с наградой на `address`. Пусто — адрес с ошибкой.
#[wasm_bindgen]
pub fn request(address: &str) -> Vec<u8> {
    parse_address(address).map(|miner| frame(&Msg::GetTemplate { miner, algo: KAWPOW })).unwrap_or_default()
}

/// Что за заготовку прислал узел: высота, предыдущий блок, наш ли алгоритм (`open`).
#[wasm_bindgen]
pub fn describe(net: &str, reply: &[u8]) -> String {
    match template(&params(net), reply) {
        Some(b) => Reply::ok().num("height", b.header.height).str("prev", &hex(&b.header.prev_hash)).bool("open", b.header.algo == KAWPOW),
        None => Reply::err("bad_template", "узел не дал заготовку"),
    }
    .line(None)
}

/// Перебор в одном потоке страницы.
#[wasm_bindgen]
pub struct Miner {
    p: Params,
    kp: KawPow,
    job: Option<Block>,
}

#[wasm_bindgen]
impl Miner {
    #[wasm_bindgen(constructor)]
    pub fn new(net: &str) -> Self {
        Self { p: params(net), kp: KawPow::default(), job: None }
    }

    /// Новая заготовка. `part` — номер потока: у каждого своя часть nonce, одно и то же не считают.
    pub fn set(&mut self, reply: &[u8], part: u16) -> bool {
        self.job = template(&self.p, reply).filter(|b| b.header.algo == KAWPOW);
        if let Some(b) = &mut self.job {
            b.header.nonce = u64::from(part) << 48;
        }
        self.job.is_some()
    }

    /// `tries` попыток. Не пусто — найден блок, готовый кадр для узла.
    pub fn run(&mut self, tries: u32) -> Vec<u8> {
        let Some(b) = &mut self.job else { return Vec::new() };
        match self.kp.mine(&b.header, u64::from(tries)) {
            Some(header) => {
                let block = Block { header, txs: std::mem::take(&mut b.txs) };
                self.job = None;
                frame(&Msg::Block(block.encode()))
            }
            None => {
                b.header = Header { nonce: b.header.nonce.wrapping_add(u64::from(tries)), ..b.header };
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_chain::Chain;
    use nxc_consensus::algo::Algo;

    #[test]
    fn finds_block_the_rules_accept() {
        let me = [7; 32];
        let mut c = Chain::new(REGTEST.clone(), 1);
        let mut b = c.template(me, 200, Algo::KawPow);
        b.header.target_kp = [0xff; 32]; // легко: проверяем путь, а не перебор
        let reply = frame(&Msg::Template { seed: [0; 32], block: b.encode() });
        assert!(describe("regtest", &reply).contains("\"open\":true"));
        let mut m = Miner::new("regtest");
        assert!(m.run(1).is_empty() && m.set(&reply, 3));
        let Ok(Msg::Block(out)) = Msg::read(&mut &m.run(4)[..], 1 << 20) else { panic!("нет блока") };
        let got = Block::decode(&out, 1 << 20, 512).unwrap();
        assert!(KawPow::default().check(&got.header) && got.txs == b.txs && got.header.nonce >> 48 == 3);
        assert!(m.run(1).is_empty(), "одно решение — один раз");

        b.header.algo = 0;
        let rx = frame(&Msg::Template { seed: [0; 32], block: b.encode() });
        assert!(describe("regtest", &rx).contains("\"open\":false") && !m.set(&rx, 0));
        assert!(describe("regtest", b"xx").contains("bad_template") && request("M1").is_empty());
    }
}
