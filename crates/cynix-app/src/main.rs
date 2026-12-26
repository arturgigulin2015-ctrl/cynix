//! Окно Cynix (этап 3 docs/APP.md, SPEC 10.1). Запускает узел и майнер через общий код
//! лаунчера (`nxc_launcher::Core`), кошелёк — для выбранного файла, и передаёт окну
//! команды `--app` и их ответы JSON как есть. Само ничего не считает и не подписывает (J-049).
//!
//! ```text
//! cynix-app [--net testnet|mainnet|regtest] [--dir ПАПКА] [--peer host:port]... [--listen host:port]
//! ```
//! Программы `nxc-node`, `nxc-miner`, `nxc-wallet` ищутся рядом с `cynix-app`.
//! Экраны — `ui/` (TypeScript `src/app.ts` → `ui/app.js` командой `npm run build`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod desktop;

use std::path::PathBuf;
use std::sync::Mutex;

use nxc_launcher::{App, Core};
use tauri::Manager;

/// Запущенные программы. Узел и майнер — под одним замком (ответы быстрые),
/// кошелёк — под своим: долгий быстрый перевод не мешает спрашивать узел.
struct State {
    core: Mutex<Option<Core>>,
    error: Mutex<String>,
    args: Vec<String>,
    bin: PathBuf,
    wallet: Mutex<Option<(App, PathBuf)>>,
}

/// Почему программы не запущены — ответом для окна.
fn start_error(st: &State) -> String {
    err(&st.error.lock().map(|e| e.clone()).unwrap_or_default())
}

fn err(text: &str) -> String {
    format!("{{\"ok\":false,\"error\":\"app\",\"text\":\"{}\"}}", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Одна строка команды: перевод строки внутри разбил бы её на две команды.
fn one_line(cmd: &str) -> String {
    cmd.replace(['\n', '\r'], " ")
}

fn call_now(st: &State, prog: &str, cmd: &str) -> String {
    let cmd = one_line(cmd);
    match prog {
        "wallet" => match st.wallet.lock() {
            Ok(mut w) => w.as_mut().map_or_else(|| err("кошелёк не открыт"), |(w, _)| w.call(&cmd).0),
            Err(_) => err("кошелёк занят"),
        },
        "node" | "miner" => match st.core.lock() {
            Ok(mut c) => match c.as_mut() {
                Some(c) => (if prog == "node" { &mut c.node } else { &mut c.miner }).call(&cmd).0,
                None => start_error(st),
            },
            Err(_) => err("программа занята"),
        },
        _ => err("нет такой программы"),
    }
}

/// Команда программе (`node`, `miner`, `wallet`) — ответ JSON строкой (docs/APP.md).
/// Выполняется в фоне: окно не замирает, пока кошелёк ищет лёгкий блок.
#[tauri::command]
async fn call(app: tauri::AppHandle, prog: String, cmd: String) -> String {
    tauri::async_runtime::spawn_blocking(move || call_now(&app.state::<State>(), &prog, &cmd)).await.unwrap_or_else(|e| err(&e.to_string()))
}

/// Сведения для окна: сеть, папка, последний кошелёк, ошибка запуска.
#[tauri::command]
fn info(st: tauri::State<State>) -> String {
    let c = st.core.lock();
    let Some(c) = c.as_ref().ok().and_then(|c| c.as_ref()) else { return start_error(&st) };
    let last = c.last_wallet();
    let params = nxc_launcher::params(&c.net);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    format!(
        "{{\"ok\":true,\"network\":\"{}\",\"dir\":\"{}\",\"last\":\"{}\",\"last_exists\":{},\"version\":\"{}\",\"service\":{},\"launched\":{},\"launch_time\":{},\"can_switch\":{}}}",
        c.net,
        esc(&c.dir.display().to_string()),
        esc(&last.display().to_string()),
        last.exists(),
        env!("CARGO_PKG_VERSION"),
        // Узел сейчас — фоновая служба (J-122): живёт и после закрытия окна.
        c.node.is_service(),
        params.is_some_and(|p| p.launched(now)),
        // 0 — дата запуска не назначена.
        params.and_then(|p| p.launch_time()).unwrap_or(0),
        !fixed_place(&st.args)
    )
}

/// Папка, порт или пиры заданы флагами: они от одной сети, менять её из окна нельзя.
fn fixed_place(args: &[String]) -> bool {
    args.iter().any(|a| matches!(a.as_str(), "--dir" | "--listen" | "--peer"))
}

/// Сменить сеть (`testnet` или `mainnet`). Сначала поднимаем новую, потом закрываем старую: не
/// поднялась — всё остаётся как было. После успеха окно перезагружает страницу. Узел-служба
/// прежней сети (J-122) продолжает работать.
#[tauri::command]
async fn set_network(app: tauri::AppHandle, net: String) -> String {
    tauri::async_runtime::spawn_blocking(move || switch(&app.state::<State>(), &net)).await.unwrap_or_else(|e| err(&e.to_string()))
}

fn switch(st: &State, net: &str) -> String {
    if !matches!(net, "testnet" | "mainnet") || fixed_place(&st.args) {
        return err("сеть нельзя сменить: папка, порт или пиры заданы при запуске");
    }
    // Замок кошелька держим всё время: вторая смена или открытие кошелька подождут.
    let Ok(mut wallet) = st.wallet.lock() else { return err("кошелёк занят") };
    if st.core.lock().is_ok_and(|c| c.as_ref().is_some_and(|c| c.net == net)) {
        return "{\"ok\":true}".into();
    }
    // `Core::start` берёт первое `--net`: новое — впереди флага, с которым запускали окно.
    let args: Vec<String> = ["--net".into(), net.to_string()].into_iter().chain(st.args.iter().cloned()).collect();
    let new = match Core::start(&args, st.bin.clone(), &mut |m| eprintln!("{m}")) {
        Ok(c) => c,
        Err(e) => return err(&e),
    };
    if let Err(e) = nxc_launcher::choose_network(net) {
        stop_core(new);
        return err(&e);
    }
    if let Some((w, _)) = wallet.take() {
        w.close("quit");
    }
    let old = st.core.lock().ok().and_then(|mut c| c.replace(new));
    if let Some(old) = old {
        stop_core(old);
    }
    "{\"ok\":true}".into()
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Открыть кошелёк из файла `path` (пусто — последний; имя без папки — в папке сети).
/// Прежний кошелёк закрывается. Файла может ещё не быть — тогда дальше `create`/`restore`.
#[tauri::command]
async fn wallet_open(app: tauri::AppHandle, path: String) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<State>();
        let Ok(mut slot) = st.wallet.lock() else { return err("кошелёк занят") };
        if let Some((w, _)) = slot.take() {
            w.close("quit");
        }
        let c = st.core.lock();
        let Some(c) = c.as_ref().ok().and_then(|c| c.as_ref()) else { return start_error(&st) };
        let p = if path.is_empty() {
            c.last_wallet()
        } else if path.contains(['/', '\\']) {
            nxc_launcher::expand(&path)
        } else {
            c.dir.join(&path)
        };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        match c.open_wallet(&p) {
            Ok(mut w) => {
                // Путь — как в списке кошельков (там он полный): по нему окно узнаёт имя
                // кошелька ещё до пароля (до `unlock` программа не знает, какой он «текущий»).
                let full = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                let r = w.call("status").0;
                *slot = Some((w, p));
                r.replacen('{', &format!("{{\"path\":\"{}\",", esc(&full.display().to_string())), 1)
            }
            Err(e) => err(&e),
        }
    })
    .await
    .unwrap_or_else(|e| err(&e.to_string()))
}

/// Запомнить открытый кошелёк как последний (после входа).
#[tauri::command]
fn wallet_remember(st: tauri::State<State>) {
    if let (Ok(w), Ok(c)) = (st.wallet.lock(), st.core.lock())
        && let (Some((_, p)), Some(c)) = (w.as_ref(), c.as_ref())
    {
        c.remember(p);
    }
}

/// Мини-окно (J-101, J-103): отдельное маленькое окно постоянного размера — как окошко
/// конференции в Zoom; большое окно прячется. Поверх других окон не встаёт. `false` — закрыть
/// мини-окно и показать большое. `kind` — что показывать: `mining` или `node` (J-106). Окна создаются в фоне: в обычной команде Tauri может зависнуть.
#[tauri::command]
async fn mini(app: tauri::AppHandle, on: bool, kind: Option<String>) -> Result<(), String> {
    let e = |x: tauri::Error| x.to_string();
    let main = app.get_webview_window("main").ok_or("нет окна")?;
    if !on {
        main.show().map_err(e)?;
        main.set_focus().map_err(e)?;
        if let Some(m) = app.get_webview_window("mini") {
            m.close().map_err(e)?;
        }
        return Ok(());
    }
    if let Some(m) = app.get_webview_window("mini") {
        m.set_focus().map_err(e)?;
    } else {
        tauri::WebviewWindowBuilder::new(&app, "mini", tauri::WebviewUrl::App(format!("index.html?mini={}", if kind.as_deref() == Some("node") { "node" } else { "mining" }).into()))
            .title("Cynix")
            .inner_size(300.0, 200.0)
            .resizable(false)
            .maximizable(false)
            .decorations(false)
            .transparent(true)
            .build()
            .map_err(e)?;
        // GTK при создании прибавляет к высоте место под заголовок, которого нет, — задаём ещё раз.
        let m = app.get_webview_window("mini").ok_or("нет окна")?;
        m.set_size(tauri::LogicalSize::new(300.0, 200.0)).map_err(e)?;
    }
    main.hide().map_err(e)
}

/// Включить свой узел (J-120): ключ кошелька (`node_secret`) идёт прямо к узлу (`node_key`) —
/// между своими программами; окну (и человеку) он не показывается. Ответ узла — как есть.
#[tauri::command]
async fn node_on(app: tauri::AppHandle) -> String {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<State>();
        let secret = nxc_launcher::field(&call_now(&st, "wallet", "node_secret"), "secret").unwrap_or_default();
        if secret.is_empty() {
            return err("кошелёк не дал ключ для узла");
        }
        call_now(&st, "node", &format!("node_key {secret}"))
    })
    .await
    .unwrap_or_else(|e| err(&e.to_string()))
}

/// Автозапуск своего узла (J-120): метка `node_auto` в папке сети — та же, что у лаунчера.
/// `on` — включить/выключить; без него — только узнать. Ответ — включён ли.
#[tauri::command]
fn node_auto(st: tauri::State<State>, on: Option<bool>) -> bool {
    let Ok(c) = st.core.lock() else { return false };
    let Some(c) = c.as_ref() else { return false };
    let f = c.dir.join("node_auto");
    match on {
        Some(true) => {
            let _ = std::fs::write(&f, "1\n");
        }
        Some(false) => {
            let _ = std::fs::remove_file(&f);
        }
        None => {}
    }
    f.exists()
}

/// «Узел в фоне» (J-122): метка `background` в папке сети — та же, что у лаунчера; действует со
/// следующего запуска. Выключили, а узел сейчас в фоне, — `stop_now` ставит метку `stop_service`:
/// остановить его при закрытии окна. Ответ — включено ли.
#[tauri::command]
fn background(st: tauri::State<State>, on: Option<bool>, stop_now: Option<bool>) -> bool {
    let Ok(c) = st.core.lock() else { return false };
    let Some(c) = c.as_ref() else { return false };
    let (f, stop) = (c.dir.join("background"), c.dir.join("stop_service"));
    match on {
        Some(true) => {
            let _ = std::fs::write(&f, "1\n");
            let _ = std::fs::remove_file(&stop);
        }
        Some(false) => {
            let _ = std::fs::remove_file(&f);
            if stop_now == Some(true) {
                let _ = std::fs::write(&stop, "1\n");
            }
        }
        None => {}
    }
    f.exists()
}

/// Значок программы по теме окна (J-129): у самих окон (Windows, macOS, X11) и в ярлыке меню
/// приложений (Linux; на Wayland панель берёт значок только оттуда).
#[tauri::command]
fn app_icon(app: tauri::AppHandle, light: bool) {
    let icon = if light { tauri::include_image!("../../assets/icons/cynix-light.png") } else { tauri::include_image!("../../assets/icons/cynix-dark.png") };
    for w in app.webview_windows().values() {
        let _ = w.set_icon(icon.clone());
    }
    #[cfg(target_os = "linux")]
    if let Err(e) = desktop::install(Some(light)) {
        eprintln!("ярлык не обновлён: {e}");
    }
}

fn shutdown(st: &State) {
    if let Ok(mut w) = st.wallet.lock()
        && let Some((w, _)) = w.take()
    {
        w.close("quit");
    }
    if let Ok(mut c) = st.core.lock()
        && let Some(c) = c.take()
    {
        stop_core(c);
    }
}

/// Закрыть майнер и узел одной сети.
fn stop_core(c: Core) {
    c.miner.close("quit");
    let mut node = c.node;
    // Фоновую службу (J-122) не останавливаем, если не попросили остановить при выходе.
    if node.is_service() && c.dir.join("stop_service").exists() {
        let _ = std::fs::remove_file(c.dir.join("stop_service"));
        node.call("stop");
    }
    node.close("stop");
}

/// Разрешить окну камеру (только её) — для чтения QR-кода адреса. На Linux WebKitGTK
/// по умолчанию выключает камеру и отклоняет запросы; на Windows и macOS спросит система.
#[cfg(target_os = "linux")]
fn allow_camera(app: &tauri::App) {
    use webkit2gtk::glib::prelude::Cast;
    use webkit2gtk::{PermissionRequestExt, SettingsExt, UserMediaPermissionRequest, WebViewExt};
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.with_webview(|wv| {
            let v = wv.inner();
            if let Some(s) = WebViewExt::settings(&v) {
                s.set_enable_media_stream(true);
            }
            v.connect_permission_request(|_, req| {
                if req.downcast_ref::<UserMediaPermissionRequest>().is_some() {
                    req.allow();
                    return true;
                }
                false
            });
        });
    }
}

fn main() {
    // Ярлык — до окна: рабочий стол должен узнать программу, когда окно появится.
    #[cfg(target_os = "linux")]
    if let Err(e) = desktop::install(None) {
        eprintln!("ярлык не создан: {e}");
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bin = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default();
    let (core, error) = match Core::start(&args, bin.clone(), &mut |m| eprintln!("{m}")) {
        Ok(c) => (Some(c), String::new()),
        Err(e) => (None, e),
    };
    let app = tauri::Builder::default()
        .manage(State { core: Mutex::new(core), error: Mutex::new(error), args, bin, wallet: Mutex::new(None) })
        .setup(|_app| {
            #[cfg(target_os = "linux")]
            allow_camera(_app);
            Ok(())
        })
        .on_window_event(|w, ev| {
            if w.label() == "mini"
                && matches!(ev, tauri::WindowEvent::Destroyed)
                && let Some(main) = w.app_handle().get_webview_window("main")
            {
                let _ = main.show();
            }
        })
        .invoke_handler(tauri::generate_handler![call, info, set_network, wallet_open, wallet_remember, mini, node_on, node_auto, background, app_icon])
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            eprintln!("окно не открылось: {e}");
            std::process::exit(1)
        });
    app.run(|h, ev| {
        if let tauri::RunEvent::Exit = ev {
            shutdown(&h.state::<State>());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_stays_one_line_and_errors_are_json() {
        // Пароль с переводом строки не должен стать второй командой программе.
        assert_eq!(one_line("unlock abc\nsend M1 9"), "unlock abc send M1 9");
        assert_eq!(err("a\"b\\c"), r#"{"ok":false,"error":"app","text":"a\"b\\c"}"#);
    }

    /// Вживую, с настоящими программами из `target/debug` (cargo build) и своей домашней папкой:
    /// `HOME=/пустая/папка cargo test -p cynix-app -- --ignored`. Тестовая → основная → тестовая.
    #[test]
    #[ignore = "запускает настоящие узлы; нужна пустая HOME"]
    fn switches_network_there_and_back() {
        let home = PathBuf::from(std::env::var("HOME").expect("HOME"));
        assert!(!home.join(".cynix").exists(), "нужна пустая HOME, а не настоящая");
        let bin = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/debug"));
        let core = Core::start(&[], bin.clone(), &mut |_| {}).expect("программы");
        assert_eq!(core.net, "testnet", "пока не выбрали — тестовая");
        let st = State { core: Mutex::new(Some(core)), error: Mutex::default(), args: vec![], bin: bin.clone(), wallet: Mutex::new(None) };
        let genesis = nxc_launcher::field(&call_now(&st, "node", "status"), "tip");
        let get = |st: &State, prog: &str, cmd: &str, key: &str| nxc_launcher::field(&call_now(st, prog, cmd), key).unwrap_or_default();

        assert_eq!(switch(&st, "bitcoin"), err("сеть нельзя сменить: папка, порт или пиры заданы при запуске"));
        assert!(switch(&st, "mainnet").contains("true"));
        assert_eq!((get(&st, "node", "status", "network").as_str(), get(&st, "node", "status", "height").as_str()), ("mainnet", "0"));
        assert_ne!(nxc_launcher::field(&call_now(&st, "node", "status"), "tip"), genesis, "другая цепь");
        // Кошелёк создаётся в папке основной сети; майнинг до запуска закрыт.
        let (path, wallet) = {
            let core = st.core.lock().expect("core");
            let c = core.as_ref().expect("core");
            let path = c.dir.join("real.nxcw");
            (path.clone(), c.open_wallet(&path).expect("кошелёк"))
        };
        assert!(path.starts_with(home.join(".cynix/mainnet")));
        *st.wallet.lock().expect("w") = Some((wallet, path.clone()));
        let address = get(&st, "wallet", "create test-password", "address");
        assert_eq!(address.len(), 60);
        assert_eq!(get(&st, "wallet", "balance", "balance"), "0");
        assert_eq!(get(&st, "miner", &format!("start {address} 1"), "error"), "not_launched");

        // Следующий запуск помнит выбор; возврат — та же тестовая папка, кошелёк закрыт.
        assert!(switch(&st, "testnet").contains("true"));
        assert_eq!(get(&st, "node", "status", "network"), "testnet");
        assert!(st.wallet.lock().expect("w").is_none() && path.exists());
        assert!(switch(&st, "mainnet").contains("true"));
        shutdown(&st);
        let again = Core::start(&[], bin, &mut |_| {}).expect("программы");
        assert_eq!(again.net, "mainnet");
        stop_core(again);
    }

    /// Ключи переводов (J-095): каждый ключ из кода окна есть во всех языках, лишних нет.
    /// Ключ в коде — строка в одинарных кавычках из заглавных латинских букв, цифр и `_`.
    #[test]
    fn every_ui_key_is_translated_in_every_language() {
        use std::collections::BTreeSet;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let code = std::fs::read_to_string(dir.join("src/app.ts")).expect("app.ts");
        let is_key = |s: &str| s.len() >= 3 && s.starts_with(|c: char| c.is_ascii_uppercase()) && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        let used: BTreeSet<&str> = code.split('\'').filter(|s| is_key(s)).collect();
        assert!(used.len() > 100, "ключи не нашлись: {}", used.len());
        let reg = std::fs::read_to_string(dir.join("ui/locales/languages.json")).expect("languages.json");
        let codes: Vec<&str> = reg.split("\"code\": \"").skip(1).filter_map(|s| s.split('"').next()).collect();
        assert!(codes.contains(&"ru") && codes.contains(&"en-US"));
        for lang in codes {
            let text = std::fs::read_to_string(dir.join(format!("ui/locales/{lang}.json"))).expect("файл языка");
            let have: BTreeSet<&str> = text.lines().filter_map(|l| l.trim().strip_prefix('"')?.split_once("\":").map(|(k, _)| k)).collect();
            let missing: Vec<_> = used.difference(&have).collect();
            let extra: Vec<_> = have.difference(&used).collect();
            assert!(missing.is_empty(), "{lang}.json: нет ключей {missing:?}");
            assert!(extra.is_empty(), "{lang}.json: лишние ключи {extra:?}");
        }
    }

    /// Тексты сайтов (J-149): у каждого языка те же ключи, что у английского (США), кроме форм числа.
    #[test]
    fn site_texts_have_same_keys_in_every_language() {
        let web = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/locales");
        let keys = |f: &str| -> Vec<String> {
            let text = std::fs::read_to_string(web.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
            let all = text.lines().filter_map(|l| l.trim().strip_prefix('"')?.split_once("\": ").map(|(k, _)| k.to_owned()));
            all.filter(|k| !k.contains(' ') && !["one", "few", "many", "other"].contains(&k.as_str())).collect()
        };
        let reg = include_str!("../ui/locales/languages.json");
        let want = keys("en-US.json");
        assert!(want.len() > 80);
        for code in reg.split("\"code\": \"").skip(1).filter_map(|s| s.split('"').next()) {
            assert_eq!(keys(&format!("{code}.json")), want, "{code}");
        }
    }
}
