//! Окно Cynix (этап 3 docs/APP.md, SPEC 10.1). Запускает узел и майнер через общий код
//! лаунчера (`nxc_launcher::Core`), кошелёк — для выбранного файла, и передаёт окну
//! команды `--app` и их ответы JSON как есть. Само ничего не считает и не подписывает (J-049).
//!
//! ```text
//! cynix-app [--net testnet|regtest] [--dir ПАПКА] [--peer host:port]... [--listen host:port]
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
    error: String,
    wallet: Mutex<Option<(App, PathBuf)>>,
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
                None => err(&st.error),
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
    let Some(c) = c.as_ref().ok().and_then(|c| c.as_ref()) else { return err(&st.error) };
    let last = c.last_wallet();
    format!(
        "{{\"ok\":true,\"network\":\"{}\",\"dir\":\"{}\",\"last\":\"{}\",\"last_exists\":{},\"version\":\"{}\",\"service\":{}}}",
        c.net,
        esc(&c.dir.display().to_string()),
        esc(&last.display().to_string()),
        last.exists(),
        env!("CARGO_PKG_VERSION"),
        // Узел сейчас — фоновая служба (J-122): живёт и после закрытия окна.
        c.node.is_service()
    )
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
        let Some(c) = c.as_ref().ok().and_then(|c| c.as_ref()) else { return err(&st.error) };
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
        c.miner.close("quit");
        let mut node = c.node;
        // Фоновую службу (J-122) не останавливаем, если не попросили остановить при выходе.
        if node.is_service() && c.dir.join("stop_service").exists() {
            let _ = std::fs::remove_file(c.dir.join("stop_service"));
            node.call("stop");
        }
        node.close("stop");
    }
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
    let (core, error) = match Core::start(&args, bin, &mut |m| eprintln!("{m}")) {
        Ok(c) => (Some(c), String::new()),
        Err(e) => (None, e),
    };
    let app = tauri::Builder::default()
        .manage(State { core: Mutex::new(core), error, wallet: Mutex::new(None) })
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
        .invoke_handler(tauri::generate_handler![call, info, wallet_open, wallet_remember, mini, node_on, node_auto, background, app_icon])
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
        assert!(codes.contains(&"ru") && codes.contains(&"en"));
        for lang in codes {
            let text = std::fs::read_to_string(dir.join(format!("ui/locales/{lang}.json"))).expect("файл языка");
            let have: BTreeSet<&str> = text.lines().filter_map(|l| l.trim().strip_prefix('"')?.split_once("\":").map(|(k, _)| k)).collect();
            let missing: Vec<_> = used.difference(&have).collect();
            let extra: Vec<_> = have.difference(&used).collect();
            assert!(missing.is_empty(), "{lang}.json: нет ключей {missing:?}");
            assert!(extra.is_empty(), "{lang}.json: лишние ключи {extra:?}");
        }
    }
}
