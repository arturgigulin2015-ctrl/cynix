//! Фоновая служба узла (J-122).
//!
//! - **Управление по локальному TCP** (`--control 127.0.0.1:ПОРТ`): те же текстовые команды, что
//!   в режиме `--app`, но узел не зависит от окна — окно закрыли, узел работает; открыли —
//!   окно подключилось к нему снова. Первая строка соединения — пароль из файла
//!   `control.token` в папке данных (создаётся при запуске, читать может только владелец):
//!   чужая программа на компьютере не сможет управлять узлом.
//! - **Уведомления рабочего стола:** узел следит за адресами (`watch`) и пишет
//!   «Пришло N NXC», «Созрело N NXC» на языке окна (`lang <код>`, J-149). Включаются и выключаются (`notify on|off`); выбор и адреса
//!   хранятся в папке данных.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nxc_chain::chain::UpdateWarning;
use nxc_chain::Tx;
use nxc_consensus::amount::format_atoms;
use nxc_crypto::wallet_keys::{address, parse_address};
use nxc_p2p::app::{Reply, Request};

use crate::{Node, log, unix_ms};

/// Что узел сообщает человеку.
pub struct Watch {
    addrs: Vec<[u8; 32]>,
    notify: bool,
    lang: String,
    maturing: HashMap<[u8; 32], u64>,
    seen_height: u64,
    dir: Option<PathBuf>,
}

impl Watch {
    pub fn new(dir: Option<PathBuf>) -> Self {
        let read = |f: &str| dir.as_ref().and_then(|d| std::fs::read_to_string(d.join(f)).ok()).unwrap_or_default();
        let addrs = read("watch.txt").lines().filter_map(parse_address).collect();
        let notify = read("notify").trim() == "on";
        let lang = read("lang").trim().to_owned();
        Self { addrs, notify, lang, maturing: HashMap::new(), seen_height: 0, dir }
    }

    /// Файл настройки в папке узла.
    pub fn file(&self, name: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(name))
    }

    fn save(&self) {
        let Some(d) = &self.dir else { return };
        let list: String = self.addrs.iter().map(|a| format!("{}\n", address(a).to_uppercase())).collect();
        let _ = std::fs::write(d.join("watch.txt"), list);
        let _ = std::fs::write(d.join("notify"), if self.notify { "on\n" } else { "off\n" });
    }
}

/// Системное уведомление: Linux — D-Bus (`gdbus`, запасной `notify-send`), Windows — всплывающая подсказка PowerShell,
/// macOS — `osascript`. Нет программы — молча пропускаем.
/// Значок уведомления — логотип пользователя без фона, осветлён: рабочий стол рисует его размером
/// 16 точек на тёмном (вшит в программу, J-128).
const ICON: &[u8] = include_bytes!("../../../assets/icons/cynix-notify.png");

/// Файл значка. В имени — хеш картинки: иначе после обновления остался бы старый файл, а рабочий
/// стол ещё и помнит картинку по имени (J-128).
fn icon_path() -> Option<PathBuf> {
    let p = std::env::temp_dir().join(format!("cynix-notify-{:02x?}.png", &nxc_crypto::hash(ICON)[..4]).replace(['[', ']', ',', ' '], ""));
    if std::fs::read(&p).ok().as_deref() != Some(ICON) {
        std::fs::write(&p, ICON).ok()?;
    }
    Some(p)
}

fn notify(text: &str) {
    log(&format!("уведомление: {text}"));
    let icon = icon_path().map(|p| p.display().to_string()).unwrap_or_default();
    let text = text.replace(['"', '\''], "");
    let _ = if cfg!(target_os = "windows") {
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms; $n = New-Object System.Windows.Forms.NotifyIcon; $n.Icon = [System.Drawing.SystemIcons]::Information; $n.Visible = $true; $n.ShowBalloonTip(8000, 'Cynix', '{text}', 'Info'); Start-Sleep 9; $n.Dispose()"
        );
        std::process::Command::new("powershell").args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps]).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("osascript").args(["-e", &format!("display notification \"{text}\" with title \"Cynix\"")]).spawn()
    } else {
        // Прямой вызов D-Bus: GNOME 50 берёт значок заголовка из app_icon (подсказку desktop-entry
        // он не принимает без ярлыка, а `notify-send -i` кладёт значок только в тело) — J-124.
        let call = |a: &[&str]| std::process::Command::new("gdbus").args(a).spawn();
        call(&["call", "--session", "-d", "org.freedesktop.Notifications", "-o", "/org/freedesktop/Notifications",
            "-m", "org.freedesktop.Notifications.Notify", "Cynix", "0", &icon, "Cynix", &text, "[]", "{}", "8000"])
            .or_else(|_| std::process::Command::new("notify-send").args(["-a", "Cynix", "-i", &icon, "Cynix", &text]).spawn())
    };
}

/// Тексты уведомлений: пришло, созрело, голосование, пора обновить. Незнакомый язык — английский.
fn words(lang: &str) -> [&'static str; 4] {
    match lang {
        "ru" => ["Пришло {0} NXC от {1}…", "Созрело {0} NXC — награды можно тратить", "Сеть голосует за обновление, которого нет в вашей версии Cynix", "Обновите Cynix: через {0} блоков эта версия перестанет работать с сетью"],
        "uk" => ["Надійшло {0} NXC від {1}…", "Дозріло {0} NXC — винагороди можна витрачати", "Мережа голосує за оновлення, якого немає у вашій версії Cynix", "Оновіть Cynix: через {0} блоків ця версія перестане працювати з мережею"],
        "es" => ["Recibiste {0} NXC de {1}…", "Maduraron {0} NXC: ya puedes gastar las recompensas", "La red vota una actualización que tu versión de Cynix no tiene", "Actualiza Cynix: dentro de {0} bloques esta versión dejará de funcionar con la red"],
        "fr" => ["{0} NXC reçus de {1}…", "{0} NXC arrivés à maturité : récompenses disponibles", "Le réseau vote une mise à jour absente de votre version de Cynix", "Mettez Cynix à jour : dans {0} blocs, cette version ne fonctionnera plus avec le réseau"],
        "de" => ["{0} NXC von {1}… erhalten", "{0} NXC gereift – Belohnungen sind verfügbar", "Das Netzwerk stimmt über ein Update ab, das deine Cynix-Version nicht enthält", "Aktualisiere Cynix: In {0} Blöcken funktioniert diese Version nicht mehr mit dem Netzwerk"],
        "pt-BR" => ["Você recebeu {0} NXC de {1}…", "{0} NXC amadureceram: as recompensas já podem ser gastas", "A rede está votando uma atualização que sua versão do Cynix não tem", "Atualize o Cynix: em {0} blocos esta versão deixará de funcionar com a rede"],
        "pl" => ["Otrzymano {0} NXC od {1}…", "Dojrzało {0} NXC – nagrody można wydawać", "Sieć głosuje nad aktualizacją, której nie ma w Twojej wersji Cynix", "Zaktualizuj Cynix: za {0} bloków ta wersja przestanie działać z siecią"],
        _ => ["Received {0} NXC from {1}…", "{0} NXC matured — rewards can be spent", "The network is voting on an update that your Cynix version does not have", "Update Cynix: in {0} blocks this version will stop working with the network"],
    }
}

/// Раз в 3 с: новые блоки — переводы на наши адреса; созревшие награды.
pub fn start_watch(node: Arc<Node>) {
    let mut warned = None;
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(3));
        let mut msgs = Vec::new();
        {
            let c = node.chain.lock().expect("цепь");
            let mut w = node.watch.lock().expect("слежка");
            let tip = c.height();
            if w.seen_height == 0 {
                w.seen_height = tip; // старое не пересказываем — только новое с запуска
            }
            for h in w.seen_height + 1..=tip {
                let Some(b) = c.block_at(h) else { continue };
                for t in &b.txs {
                    if let Tx::Transfer(x) = t
                        && x.from != x.to
                        && x.amount > 0
                        && w.addrs.contains(&x.to)
                    {
                        msgs.push(words(&w.lang)[0].replace("{0}", &format_atoms(x.amount)).replace("{1}", &address(&x.from).to_uppercase()[..8]));
                    }
                }
            }
            // Программа устарела (SPEC 12.5) — один раз на каждое предупреждение.
            let warning = c.update_warning();
            if warning != warned {
                warned = warning;
                let text = match warning {
                    Some(UpdateWarning::Voting) => Some(words(&w.lang)[2].to_owned()),
                    Some(UpdateWarning::LockedIn { active_at }) => Some(words(&w.lang)[3].replace("{0}", &active_at.saturating_sub(tip).to_string())),
                    None => None,
                };
                if let Some(t) = text {
                    log(&format!("ВНИМАНИЕ: {t}"));
                    msgs.push(t);
                }
            }
            w.seen_height = tip;
            let addrs = w.addrs.clone();
            for a in addrs {
                let now = c.state.maturing_for(&a);
                let before = w.maturing.insert(a, now);
                if let Some(b) = before
                    && now < b
                {
                    msgs.push(words(&w.lang)[1].replace("{0}", &format_atoms(b - now)));
                }
            }
            if !w.notify {
                msgs.clear();
            }
        }
        for m in msgs {
            notify(&m);
        }
    });
}

/// Команды слежки: `lang <код языка>`, `watch <адрес>`, `unwatch <адрес>`, `notify on|off|status`.
pub fn reply(node: &Node, r: &Request) -> Option<Reply> {
    let mut w = node.watch.lock().expect("слежка");
    match r.cmd.as_str() {
        "watch" | "unwatch" => {
            let a = parse_address(r.arg(0)?)?;
            w.addrs.retain(|x| *x != a);
            if r.cmd == "watch" {
                w.addrs.push(a);
            }
            w.save();
        }
        "lang" => {
            r.arg(0)?.clone_into(&mut w.lang);
            if let Some(f) = w.file("lang") {
                let _ = std::fs::write(f, format!("{}\n", w.lang));
            }
        }
        "notify" => {
            match r.arg(0) {
                Some("on") => w.notify = true,
                Some("off") => w.notify = false,
                _ => {}
            }
            w.save();
        }
        _ => return None,
    }
    Some(Reply::ok().bool("notify", w.notify).num("watched", w.addrs.len() as u64))
}

/// Управление по локальному TCP. `handler` — те же команды, что у `--app`.
/// Обработчик команды окна.
pub type Command = Arc<dyn Fn(&Request) -> Option<Reply> + Send + Sync>;

pub fn control(addr: &str, token_file: PathBuf, handler: Command) {
    let seed = nxc_crypto::hash_parts(&[b"control", &unix_ms().to_le_bytes(), &std::process::id().to_le_bytes()]);
    let token: String = seed.iter().map(|b| format!("{b:02x}")).collect();
    {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        match o.open(&token_file).and_then(|mut f| f.write_all(token.as_bytes())) {
            Ok(()) => {}
            Err(e) => {
                log(&format!("не записать {}: {e} — управление выключено", token_file.display()));
                return;
            }
        }
    }
    let listener = match TcpListener::bind(addr) {
        Ok(l) => l,
        Err(e) => {
            log(&format!("управление: не открыть {addr}: {e}"));
            return;
        }
    };
    log(&format!("управление: {addr} (пароль в {})", token_file.display()));
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let (token, handler) = (token.clone(), handler.clone());
            std::thread::spawn(move || {
                let Ok(w) = s.try_clone() else { return };
                let mut reader = BufReader::new(s);
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() || first.trim() != token {
                    return; // чужой — молча закрываем
                }
                nxc_p2p::app::serve("nxc-node", &[], reader, w, |r| handler(r));
            });
        }
    });
}

/// Слежка — общее поле узла.
pub type WatchCell = Mutex<Watch>;
