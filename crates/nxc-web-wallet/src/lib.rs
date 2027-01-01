//! Кошелёк на странице (J-140, docs/WEB.md). Правил и криптографии здесь нет: команды `--app` уходят
//! в `nxc_wallet::app_mode`, а время, файлы и связь даёт `web/wallet/worker.js`.

use std::cell::RefCell;

use nxc_consensus::Params;
use nxc_consensus::params::{MAINNET, REGTEST, TESTNET};
use nxc_p2p::app::{Reply, Request};
use nxc_wallet::app_mode::App;
use nxc_wallet::sys::{self, Host};
use nxc_wallet::{NodeClient, keystore};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = host)]
    fn now() -> u64;
    #[wasm_bindgen(js_namespace = host)]
    fn sleep(ms: u32);
    #[wasm_bindgen(js_namespace = host)]
    fn read(path: &str) -> Option<Vec<u8>>;
    #[wasm_bindgen(js_namespace = host)]
    fn write(path: &str, data: &[u8]);
    #[wasm_bindgen(js_namespace = host)]
    fn remove(path: &str);
    #[wasm_bindgen(js_namespace = host, catch)]
    fn rpc(frames: &[u8]) -> Result<Vec<u8>, JsValue>;
}

struct Page;

impl Host for Page {
    fn now_ms(&self) -> u64 {
        now()
    }
    fn sleep_ms(&self, ms: u64) {
        sleep(ms.min(u64::from(u32::MAX)) as u32);
    }
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        read(path)
    }
    fn write(&self, path: &str, data: &[u8]) -> Result<(), String> {
        write(path, data);
        Ok(())
    }
    fn remove(&self, path: &str) {
        remove(path);
    }
    fn rpc(&self, frames: &[u8]) -> Result<Vec<u8>, String> {
        rpc(frames).map_err(|e| e.as_string().unwrap_or_else(|| "нет связи".into()))
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn params(net: &str) -> Params {
    match net {
        // Сайт выкладывается до запуска: дату (она объявлена, секрета в ней нет) вписывает `web.sh … auto` (J-162).
        "mainnet" => match option_env!("CYNIX_LAUNCH").and_then(|v| v.parse().ok()) {
            Some(at) if MAINNET.launch_time().is_none() => nxc_consensus::Params { genesis_time: at, ..MAINNET.clone() },
            _ => MAINNET.clone(),
        },
        "regtest" => REGTEST.clone(),
        _ => TESTNET.clone(),
    }
}

fn run(app: &mut App, line: &str) -> String {
    let Some(r) = Request::parse(line) else { return Reply::err("unknown_cmd", "пустая команда").line(None) };
    app.handle(&r).unwrap_or_else(|e| e).line(None)
}

/// Сведения о сети для окна; вызывается первым.
#[wasm_bindgen]
pub fn info(net: &str) -> String {
    sys::set_host(Box::new(Page));
    let p = params(net);
    Reply::ok()
        .str("network", p.name)
        .str("version", env!("CARGO_PKG_VERSION"))
        .bool("launched", p.launched(sys::now_secs()))
        .num("launch_time", p.launch_time().unwrap_or(0))
        .line(None)
}

/// Выбрать файл кошелька; прежний кошелёк закрывается, ключ стирается из памяти.
#[wasm_bindgen]
pub fn open(net: &str, path: &str) -> String {
    APP.with_borrow_mut(|a| {
        let app = a.insert(App::new(params(net), path.into(), Some("шлюз".into()), None, "wallets.txt".into()));
        run(app, "status")
    })
}

#[wasm_bindgen]
pub fn call(line: &str) -> String {
    APP.with_borrow_mut(|a| match a {
        Some(app) => run(app, line),
        None => Reply::err("no_file", "кошелёк не выбран").line(None),
    })
}

/// Отвечает ли сеть и какая у неё высота.
#[wasm_bindgen]
pub fn node_status(net: &str) -> String {
    let p = params(net);
    match NodeClient::connect(&p, "", None).and_then(|mut n| n.account(&[0; 32], 0)) {
        Ok(a) => Reply::ok().str("network", p.name).num("height", a.height),
        Err(e) => Reply::err("node_offline", &e.to_string()),
    }
    .line(None)
}

/// Файл с диска человека: наш ли он и зашифрован ли (открытые слова на странице не храним).
#[wasm_bindgen]
pub fn is_wallet_file(data: &[u8]) -> bool {
    keystore::is_encrypted(data)
}
