//! Помощники лаунчера: связь с программой в режиме `--app` и чтение её ответов (docs/APP.md, J-051).

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Значение поля `key` из ответа-строки JSON (плоский объект; в списке — первое вхождение).
/// Строка возвращается без кавычек и с раскрытыми `\"`, `\\`, `\n`; число и `true/false` — как есть.
pub fn field(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":");
    let start = json.find(&pat)? + pat.len();
    let rest = &json[start..];
    if let Some(body) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = body.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'u' => {
                        let code: String = chars.by_ref().take(4).collect();
                        out.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
                    }
                    c => out.push(c),
                },
                c => out.push(c),
            }
        }
        None
    } else {
        let end = rest.find([',', '}', ']']).unwrap_or(rest.len());
        Some(rest[..end].trim().to_string())
    }
}

/// Элементы списка `key` (`[{…},{…}]`) — каждый строкой, чтобы читать их через `field`.
pub fn items(json: &str, key: &str) -> Vec<String> {
    let pat = format!("\"{key}\":[");
    let Some(start) = json.find(&pat) else { return vec![] };
    let rest = &json[start + pat.len()..];
    let (mut depth, mut from, mut out) = (0usize, 0usize, Vec::new());
    for (i, c) in rest.char_indices() {
        match c {
            '{' => {
                if depth == 0 {
                    from = i;
                }
                depth += 1;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    out.push(rest[from..=i].to_string());
                }
            }
            ']' if depth == 0 => break,
            _ => {}
        }
    }
    out
}

/// Ответ программы.
pub struct Resp(pub String);

impl Resp {
    pub fn ok(&self) -> bool {
        field(&self.0, "ok").as_deref() == Some("true")
    }
    pub fn get(&self, key: &str) -> String {
        field(&self.0, key).unwrap_or_default()
    }
    /// Текст ошибки для человека.
    pub fn text(&self) -> String {
        let t = self.get("text");
        if t.is_empty() { self.0.clone() } else { t }
    }
}

/// Запущенная программа ядра в режиме `--app`.
pub struct App {
    pub name: String,
    /// `None` — подключились к фоновой службе по TCP (J-122): закрытие окна её не останавливает.
    child: Option<Child>,
    input: Box<dyn Write + Send>,
    output: BufReader<Box<dyn Read + Send>>,
    /// Версия из строки готовности: общение узлов, затем номер программы. Старые не называют первую — 0.
    build: Vec<u64>,
}

/// Что новее: `[протокол, 0, 4, 2]`.
fn build_of(ready: &Resp) -> Vec<u64> {
    let version = ready.get("version");
    let numbers = version.split('-').next().unwrap_or_default().split('.').map(|n| n.parse().unwrap_or(0));
    std::iter::once(ready.get("protocol").parse().unwrap_or(0)).chain(numbers).collect()
}

impl App {
    /// Запустить и дождаться строки готовности. Журнал программы — в файл `log`.
    pub fn start(exe: &std::path::Path, args: &[String], log: &std::path::Path) -> Result<Self, String> {
        let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let err = std::fs::File::create(log).map_err(|e| format!("журнал {}: {e}", log.display()))?;
        let mut child = Command::new(exe)
            .args(args)
            .arg("--app")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(err)
            .spawn()
            .map_err(|e| format!("не запустить {}: {e}", exe.display()))?;
        let input: Box<dyn Write + Send> = Box::new(child.stdin.take().ok_or("нет ввода")?);
        let output: Box<dyn Read + Send> = Box::new(child.stdout.take().ok_or("нет вывода")?);
        let mut app = Self { name, child: Some(child), input, output: BufReader::new(output), build: Vec::new() };
        let first = app.read().map_err(|e| format!("{} не запустился: {e}; журнал {}", app.name, log.display()))?;
        if !first.ok() {
            return Err(format!("{}: {}", app.name, first.text()));
        }
        app.build = build_of(&first);
        Ok(app)
    }

    /// Подключиться к фоновой службе узла (J-122): адрес управления и пароль из `control.token`.
    pub fn connect(addr: &str, token_file: &Path) -> Result<Self, String> {
        let token = std::fs::read_to_string(token_file).map_err(|e| format!("пароль службы {}: {e}", token_file.display()))?;
        let sa: std::net::SocketAddr = addr.parse().map_err(|_| format!("адрес {addr}"))?;
        let s = std::net::TcpStream::connect_timeout(&sa, std::time::Duration::from_secs(2)).map_err(|e| format!("служба {addr}: {e}"))?;
        let w = s.try_clone().map_err(|e| e.to_string())?;
        let mut app = Self { name: "nxc-node".into(), child: None, input: Box::new(w), output: BufReader::new(Box::new(s)), build: Vec::new() };
        writeln!(app.input, "{}", token.trim()).map_err(|e| e.to_string())?;
        let first = app.read()?;
        if !first.ok() {
            return Err(first.text());
        }
        app.build = build_of(&first);
        Ok(app)
    }

    /// Это фоновая служба (подключились по TCP), а не дочерняя программа.
    pub const fn is_service(&self) -> bool {
        self.child.is_none()
    }

    fn read(&mut self) -> Result<Resp, String> {
        loop {
            let mut line = String::new();
            if self.output.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                return Err("программа закрылась".into());
            }
            if line.starts_with('{') {
                return Ok(Resp(line.trim().to_string()));
            }
        }
    }

    /// Команда и ответ. Если программа упала — ответ с ошибкой, а не паника.
    pub fn call(&mut self, cmd: &str) -> Resp {
        if let Err(e) = writeln!(self.input, "{cmd}").and_then(|()| self.input.flush()) {
            return Resp(format!("{{\"ok\":false,\"error\":\"dead\",\"text\":\"{} не отвечает: {e}\"}}", self.name));
        }
        self.read().unwrap_or_else(|e| Resp(format!("{{\"ok\":false,\"error\":\"dead\",\"text\":\"{}: {e}\"}}", self.name)))
    }

    /// Закрыть: команда (`quit` или `stop`), потом ждать до 10 с, потом силой.
    /// Фоновую службу закрытие не останавливает — только отключаемся (остановить: `call("stop")`).
    pub fn close(mut self, cmd: &str) {
        let Some(mut child) = self.child.take() else { return };
        let _ = writeln!(self.input, "{cmd}");
        let _ = self.input.flush();
        for _ in 0..100 {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Папка `~/…` → полный путь.
pub fn expand(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"))) {
        (Some(rest), Ok(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(p),
    }
}

/// Правила сети по имени; `None` — нет такой сети.
pub const fn params(net: &str) -> Option<&'static nxc_consensus::Params> {
    use nxc_consensus::params::{MAINNET, REGTEST, TESTNET};
    match net.as_bytes() {
        b"mainnet" => Some(&MAINNET),
        b"testnet" => Some(&TESTNET),
        b"regtest" => Some(&REGTEST),
        _ => None,
    }
}

/// Порты узла: у сетей разные, чтобы обе могли работать на одном компьютере.
fn base_port(net: &str) -> u16 {
    match net {
        "mainnet" => 9_343,
        "regtest" => 19_400,
        _ => 9_333,
    }
}

fn network_file() -> PathBuf {
    expand("~/.cynix/network")
}

/// Сеть, выбранная человеком в настройках. Не выбирал — основная, когда ей назначена дата; но у кого
/// уже есть папка тестовой сети, тот остаётся в ней: иначе показалось бы, что кошелёк пропал (J-152).
fn chosen_network() -> String {
    let saved = std::fs::read_to_string(network_file()).ok();
    let dated = nxc_consensus::params::MAINNET.launch_time().is_some();
    network_or_default(saved.as_deref(), dated, expand("~/.cynix/testnet").exists()).into()
}

fn network_or_default(saved: Option<&str>, dated: bool, tested: bool) -> &'static str {
    match saved.map(str::trim) {
        Some("mainnet") => "mainnet",
        Some("testnet") => "testnet",
        _ if dated && !tested => "mainnet",
        _ => "testnet",
    }
}

/// Запомнить выбранную сеть — для окна и лаунчера в терминале.
pub fn choose_network(net: &str) -> Result<(), String> {
    let f = network_file();
    f.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&f, format!("{net}\n"))).map_err(|e| format!("{}: {e}", f.display()))
}

/// Порт управления фоновой службой = порт узла + столько (9333 → 9433), J-122.
pub const CONTROL_OFFSET: u16 = 100;

/// Запустить узел отдельной службой (без окна, своя группа процессов — не закроется вместе с
/// терминалом или окном) и подключиться к нему.
fn start_service(exe: &Path, node_args: &[String], control: &str, dir: &Path) -> Result<App, String> {
    let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("node.log")).map_err(|e| format!("журнал: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.args(node_args).arg("--control").arg(control).stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd.spawn().map_err(|e| format!("не запустить службу узла: {e}"))?;
    let token = dir.join("chain").join("control.token");
    for _ in 0..150 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if let Ok(app) = App::connect(control, &token) {
            return Ok(app);
        }
    }
    Err(format!("служба узла не ответила; журнал {}", dir.join("node.log").display()))
}

/// Запущенное ядро: узел и майнер (кошелёк открывается отдельно — после выбора файла).
/// Общее для лаунчера в терминале и окна `cynix-app`.
pub struct Core {
    pub net: String,
    pub dir: PathBuf,
    pub bin: PathBuf,
    pub node_addr: String,
    pub node: App,
    pub miner: App,
}

impl Core {
    /// Разобрать флаги (`--net`, `--dir`, `--listen`, `--peer`) и запустить узел и майнер.
    /// `bin` — папка с программами. `note` — сообщение человеку (например, «это окно № 2»).
    pub fn start(args: &[String], bin: PathBuf, note: &mut dyn FnMut(&str)) -> Result<Self, String> {
        let get = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
        let net = get("--net").unwrap_or_else(chosen_network);
        if params(&net).is_none() {
            return Err("сеть: mainnet, testnet или regtest".into());
        }
        let (host, base) = (if net == "regtest" { "127.0.0.1" } else { "0.0.0.0" }, base_port(&net));
        // Фоновая служба узла уже работает (J-122) — подключаемся к ней, а не запускаем второй узел.
        if get("--dir").is_none() && get("--listen").is_none() {
            let dir = expand(&format!("~/.cynix/{net}"));
            let control = format!("127.0.0.1:{}", base + CONTROL_OFFSET);
            if let Ok(mut node) = App::connect(&control, &dir.join("chain").join("control.token")) {
                let node_addr = format!("127.0.0.1:{base}");
                let exe = |n: &str| bin.join(format!("{n}{}", std::env::consts::EXE_SUFFIX));
                let miner = App::start(&exe("nxc-miner"), &["--net".into(), net.clone(), "--node".into(), node_addr.clone()], &dir.join("miner.log"))?;
                // В фоне остался узел прошлой версии: новый кошелёк с ним не договорится (J-138).
                // Майнер — из нашей сборки, по нему и сравниваем. Более новый узел не трогаем.
                if node.build >= miner.build {
                    note("Cynix: подключаюсь к узлу, который работает в фоне.");
                    return Ok(Self { net, dir, bin, node_addr, node, miner });
                }
                note("Cynix: в фоне старый узел — заменяю его новым.");
                miner.close("quit");
                node.call("stop");
                drop(node);
                let free = |port: u16| std::net::TcpListener::bind((host, port)).is_ok();
                for _ in 0..200 {
                    if free(base) && free(base + CONTROL_OFFSET) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
        // Второе окно (J-085): порт занят первым — берём следующий порт и свою
        // папку (`testnet-2`, …): своя цепь, свой кошелёк, свой список кошельков.
        let copy = if get("--dir").is_none() && get("--listen").is_none() && net != "regtest" {
            (0..9u16).find(|k| std::net::TcpListener::bind((host, base + k)).is_ok()).unwrap_or(0)
        } else {
            0
        };
        if copy > 0 {
            note(&format!("Cynix уже открыт — это окно № {}: отдельная папка и порт {}.", copy + 1, base + copy));
        }
        let dir = get("--dir").map_or_else(
            || expand(&if copy == 0 { format!("~/.cynix/{net}") } else { format!("~/.cynix/{net}-{}", copy + 1) }),
            |d| expand(&d),
        );
        std::fs::create_dir_all(&dir).map_err(|e| format!("папка {}: {e}", dir.display()))?;
        let listen = get("--listen").unwrap_or_else(|| format!("{host}:{}", base + copy));
        let port = listen.rsplit_once(':').map_or("19400", |(_, p)| p);
        let node_addr = format!("127.0.0.1:{port}");
        let mut node_args = vec!["--net".into(), net.clone(), "--listen".into(), listen.clone(), "--data".into(), dir.join("chain").display().to_string()];
        if net == "regtest" {
            node_args.extend(["--pow".into(), "--dev-clock".into()]);
        }
        for (i, a) in args.iter().enumerate() {
            if a == "--peer"
                && let Some(p) = args.get(i + 1)
            {
                node_args.extend(["--peer".into(), p.clone()]);
            }
        }
        note(&format!("Cynix: запускаю узел (сеть {net}, папка {})…", dir.display()));
        let exe = |n: &str| bin.join(format!("{n}{}", std::env::consts::EXE_SUFFIX));
        // «Узел в фоне» включён (J-122): узел — отдельная служба, живёт после закрытия окна.
        let node = if copy == 0 && dir.join("background").exists() {
            let control = format!("127.0.0.1:{}", port.parse::<u16>().unwrap_or(base) + CONTROL_OFFSET);
            start_service(&exe("nxc-node"), &node_args, &control, &dir)?
        } else {
            App::start(&exe("nxc-node"), &node_args, &dir.join("node.log"))?
        };
        let miner = App::start(&exe("nxc-miner"), &["--net".into(), net.clone(), "--node".into(), node_addr.clone()], &dir.join("miner.log"))?;
        Ok(Self { net, dir, bin, node_addr, node, miner })
    }

    fn conf(&self) -> PathBuf {
        self.dir.join("launcher.conf")
    }

    /// Путь последнего кошелька (или файл по умолчанию в папке).
    pub fn last_wallet(&self) -> PathBuf {
        std::fs::read_to_string(self.conf())
            .ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("wallet=").map(PathBuf::from)))
            .unwrap_or_else(|| self.dir.join("wallet.nxcw"))
    }

    /// Запомнить кошелёк, в который вошли.
    pub fn remember(&self, path: &Path) {
        let _ = std::fs::write(self.conf(), format!("wallet={}\n", path.display()));
    }

    /// Запустить программу кошелька для файла `path` (файла может ещё не быть — для create/restore).
    pub fn open_wallet(&self, path: &Path) -> Result<App, String> {
        let args = vec!["--net".into(), self.net.clone(), "--file".into(), path.display().to_string(), "--node".into(), self.node_addr.clone(), "--list".into(), self.dir.join("wallets.txt").display().to_string()];
        App::start(&self.bin.join(format!("nxc-wallet{}", std::env::consts::EXE_SUFFIX)), &args, &self.dir.join("wallet.log"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Регрессия J-138: узел прошлой версии отличаем от своего, более новый — не старый.
    #[test]
    fn old_node_is_recognised() {
        let b = |s: &str| build_of(&Resp(s.into()));
        let mine = b(r#"{"ok":true,"version":"0.4.2-testnet","protocol":11}"#);
        assert!(b(r#"{"ok":true,"version":"0.4.1-testnet"}"#) < mine);
        assert!(b(r#"{"ok":true,"version":"0.4.2-testnet"}"#) < mine);
        assert!(b(r#"{"ok":true,"version":"0.4.10-testnet","protocol":11}"#) > mine);
        assert_eq!(b(r#"{"ok":true,"version":"0.4.2","protocol":11}"#), mine);
    }

    #[test]
    fn networks_do_not_share_ports() {
        // Второе окно берёт порты base..base+9, служба — порт + 100: сети не должны пересечься.
        let all: Vec<u16> = ["mainnet", "testnet", "regtest"].iter().flat_map(|n| (0..9).flat_map(|k| [base_port(n) + k, base_port(n) + k + CONTROL_OFFSET])).collect();
        assert_eq!(all.iter().collect::<std::collections::BTreeSet<_>>().len(), all.len());
        assert!(params("mainnet").is_some_and(|p| p.name == "mainnet") && params("bitcoin").is_none());
    }

    #[test]
    fn newcomers_get_mainnet_testers_stay() {
        assert_eq!(network_or_default(None, false, false), "testnet", "даты нет — основной сети ещё нет");
        assert_eq!(network_or_default(None, true, false), "mainnet");
        assert_eq!(network_or_default(None, true, true), "testnet");
        assert_eq!(network_or_default(Some("mainnet\n"), true, true), "mainnet");
        assert_eq!(network_or_default(Some("testnet\n"), true, false), "testnet");
    }

    #[test]
    fn reads_fields_and_lists() {
        let j = r#"{"id":2,"ok":true,"balance":5,"balance_nxc":"5 963.1","t":"a\"b\nc","peers":[{"addr":"1.2.3.4:9","height":7},{"addr":"x","height":8}]}"#;
        assert_eq!(field(j, "ok").as_deref(), Some("true"));
        assert_eq!(field(j, "balance").as_deref(), Some("5"));
        assert_eq!(field(j, "balance_nxc").as_deref(), Some("5 963.1"));
        assert_eq!(field(j, "t").as_deref(), Some("a\"b\nc"));
        assert_eq!(field(j, "nope"), None);
        let p = items(j, "peers");
        assert_eq!(p.len(), 2);
        assert_eq!(field(&p[1], "height").as_deref(), Some("8"));
        assert!(items(r#"{"peers":[]}"#, "peers").is_empty());
    }
}
