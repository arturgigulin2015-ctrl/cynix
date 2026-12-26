//! Лаунчер Cynix в терминале (J-051, docs/APP.md). Запускаешь одну программу — она сама
//! запускает узел, кошелёк и майнер (режим `--app`) и ведёт по меню с номерами.
//!
//! ```text
//! nxc-launcher [--mode terminal|window] [--net testnet|mainnet|regtest] [--dir ПАПКА] [--peer host:port]... [--listen host:port]
//! ```
//! Папка по умолчанию — `~/.cynix/<сеть>`: там цепь, журналы программ, кошелёк и `launcher.conf`
//! (путь последнего кошелька). Программы ищутся рядом с лаунчером.
//! В regtest узел работает с настоящей проверкой работы (`--pow`) и быстрыми часами —
//! так встроенный майнер находит блоки за секунды.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use nxc_launcher::{App, Core, Resp, expand, field, items};

/// Ввод закончился (Ctrl+D) — выходим аккуратно.
struct Quit;

struct Ui {
    lines: std::io::Lines<std::io::StdinLock<'static>>,
}

impl Ui {
    fn ask(&mut self, q: &str) -> Result<String, Quit> {
        print!("{q}");
        let _ = std::io::stdout().flush();
        match self.lines.next() {
            Some(Ok(l)) => Ok(l.trim().to_string()),
            _ => Err(Quit),
        }
    }

    /// Пароль без показа на экране; если терминала нет (скрипт) — обычной строкой.
    fn password(&mut self, q: &str) -> Result<String, Quit> {
        match rpassword::prompt_password(q) {
            Ok(p) => Ok(p),
            Err(_) => self.ask(q),
        }
    }

    fn pause(&mut self) -> Result<(), Quit> {
        self.ask("\n  Enter — дальше ").map(|_| ())
    }

    /// Меню: заголовок, пункты (номер, текст). Возвращает выбранный номер.
    fn menu(&mut self, title: &str, items: &[(&str, &str)]) -> Result<String, Quit> {
        loop {
            println!("\n=== {title} ===");
            for (k, t) in items.iter().filter(|(_, t)| !t.is_empty()) {
                println!("  {k}) {t}");
            }
            let a = self.ask("Выбор: ")?;
            if items.iter().any(|(k, _)| *k == a) {
                return Ok(a);
            }
            println!("  Нет такого пункта — введите номер из списка.");
        }
    }

    fn yes(&mut self, q: &str) -> Result<bool, Quit> {
        Ok(matches!(self.ask(&format!("{q} (д/н): "))?.to_lowercase().as_str(), "д" | "да" | "y" | "yes"))
    }
}

struct Launcher {
    core: Core,
    wallet: Option<App>,
    address: String,
}

/// Поля ядра (`net`, `dir`, `node`, `miner`…) читаются прямо как поля лаунчера.
impl std::ops::Deref for Launcher {
    type Target = Core;
    fn deref(&self) -> &Core {
        &self.core
    }
}
impl std::ops::DerefMut for Launcher {
    fn deref_mut(&mut self) -> &mut Core {
        &mut self.core
    }
}

fn say(r: &Resp, ok: &str) {
    if r.ok() {
        println!("  ✔ {ok}");
    } else {
        println!("  ✘ {}", r.text());
    }
}

impl Launcher {
    fn dialog(args: &[&str]) -> Option<PathBuf> {
        let out = std::process::Command::new("zenity").args(args).stderr(std::process::Stdio::null()).output().ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !s.is_empty()).then(|| PathBuf::from(s))
    }

    /// Куда сохранить новый кошелёк: папка (окном или путём) и название файла (J-069).
    fn ask_save_path(&self, ui: &mut Ui) -> Result<PathBuf, Quit> {
        loop {
            let def_dir = self.last_wallet().parent().map_or_else(|| self.dir.clone(), Path::to_path_buf);
            println!("  Папка: Enter — {} | 1 — выбрать в окне | 2 — вписать путь", def_dir.display());
            let dir = match ui.ask("Выбор: ")?.as_str() {
                "1" => match Self::dialog(&["--file-selection", "--directory", "--title=Папка для кошелька Cynix"]) {
                    Some(d) => d,
                    None => {
                        println!("  Окно не открылось (или отменено) — впишите путь.");
                        expand(&ui.ask("Путь к папке: ")?)
                    }
                },
                "2" => expand(&ui.ask("Путь к папке: ")?),
                _ => def_dir,
            };
            let name = ui.ask("Название кошелька [Enter — wallet]: ")?;
            let name = if name.is_empty() { "wallet".to_string() } else { name };
            let file = if Path::new(&name).extension().is_some() { name } else { format!("{name}.nxcw") };
            let path = dir.join(file);
            if path.exists() {
                println!("  Файл {} уже есть — выберите другое название (старый не трогаем).", path.display());
                continue;
            }
            return Ok(path);
        }
    }

    /// Какой кошелёк открыть: Enter — последний, окно выбора файла или путь (J-069).
    fn ask_path(&self, ui: &mut Ui, default: &Path) -> Result<PathBuf, Quit> {
        println!("  Кошелёк: Enter — {} | 1 — выбрать в окне | 2 — вписать путь к файлу", default.display());
        Ok(match ui.ask("Выбор: ")?.as_str() {
            "1" => match Self::dialog(&["--file-selection", "--title=Файл кошелька Cynix", "--file-filter=Кошелёк Cynix | *.nxcw", "--file-filter=Все файлы | *"]) {
                Some(f) => f,
                None => {
                    println!("  Окно не открылось (или отменено) — впишите путь.");
                    expand(&ui.ask("Путь к файлу кошелька: ")?)
                }
            },
            "2" => expand(&ui.ask("Путь к файлу кошелька: ")?),
            _ => default.to_path_buf(),
        })
    }

    fn new_password(ui: &mut Ui) -> Result<String, Quit> {
        loop {
            let a = ui.password("Придумайте пароль (не короче 8 символов): ")?;
            if a.chars().count() < 8 {
                println!("  Слишком короткий.");
                continue;
            }
            if ui.password("Повторите пароль: ")? == a {
                return Ok(a);
            }
            println!("  Пароли не совпали, ещё раз.");
        }
    }

    /// Экран входа: пока не вошли или не вышли из программы.
    fn login(&mut self, ui: &mut Ui) -> Result<bool, Quit> {
        // Запомненный кошелёк — сразу пароль (Enter без пароля — меню входа).
        let last = self.last_wallet();
        if last.exists() {
            println!("\nКошелёк: {}", last.display());
            self.unlock_file(ui, &last, true)?;
            if self.wallet.is_some() {
                return Ok(true);
            }
        }
        loop {
            let last = self.last_wallet();
            let list = self.wallet_list(&last);
            println!("\n=== {} ===", Self::title(&self.net));
            println!("  1) Создать новый кошелёк\n  2) Войти из файла\n  3) Восстановить по 12 словам\n  0) Выход");
            if list.is_empty() {
                println!("  Кошельков пока нет — создайте новый или восстановите по словам.");
            } else {
                println!("  Ваши кошельки — номер, затем пароль:");
                Self::print_wallets(&list, 4);
            }
            let a = ui.ask("Выбор: ")?;
            match a.as_str() {
                "1" => self.create(ui, false)?,
                "2" => self.unlock(ui, &last)?,
                "3" => self.create(ui, true)?,
                "0" => return Ok(false),
                _ => match a.parse::<usize>().ok().and_then(|k| k.checked_sub(4)).and_then(|k| list.get(k)) {
                    Some(w) => {
                        println!("\nКошелёк «{}»", field(w, "name").unwrap_or_default());
                        self.unlock_file(ui, Path::new(&field(w, "path").unwrap_or_default()), false)?;
                    }
                    None => println!("  Нет такого пункта."),
                },
            }
            if self.wallet.is_some() {
                return Ok(true);
            }
        }
    }

    fn create(&mut self, ui: &mut Ui, restore: bool) -> Result<(), Quit> {
        let words = if restore {
            let w = ui.ask("Введите 12 слов через пробел: ")?.to_lowercase();
            if w.split_whitespace().count() != 12 {
                println!("  Нужно ровно 12 слов.");
                return Ok(());
            }
            w.split_whitespace().collect::<Vec<_>>().join(" ")
        } else {
            String::new()
        };
        println!("Куда сохранить файл кошелька? Он зашифрован паролем; без пароля и без слов его не открыть.");
        let path = self.ask_save_path(ui)?;
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let pass = Self::new_password(ui)?;
        let mut w = match self.open_wallet(&path) {
            Ok(w) => w,
            Err(e) => {
                println!("  ✘ {e}");
                return Ok(());
            }
        };
        let r = if restore { w.call(&format!("restore {words} {pass}")) } else { w.call(&format!("create {pass}")) };
        if !r.ok() {
            println!("  ✘ {}", r.text());
            w.close("quit");
            return Ok(());
        }
        if !restore {
            let words = r.get("words");
            let list: Vec<&str> = words.split(' ').collect();
            println!("\n  ВАШИ 12 СЛОВ — запишите на бумаге по порядку. Это единственный способ вернуть деньги,");
            println!("  если забудете пароль или потеряете компьютер. Никому их не показывайте.\n");
            for (i, w) in list.iter().enumerate() {
                print!("  {:>2}. {w:<10}", i + 1);
                if i % 4 == 3 {
                    println!();
                }
            }
            loop {
                ui.ask("\n  Записали? Нажмите Enter ")?;
                // Проверка: одно слово наугад (по времени — без случайных библиотек).
                let k = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0) % 12) as usize;
                if ui.ask(&format!("  Проверка: напишите слово № {}: ", k + 1))?.to_lowercase() == list[k] {
                    break;
                }
                println!("  Неверно. Посмотрите на список выше и запишите внимательно.");
            }
            print!("\x1b[2J\x1b[H"); // убрать слова с экрана
        }
        self.address = r.get("address");
        println!("  ✔ Кошелёк сохранён в {}\n  Адрес: {}", path.display(), self.address);
        self.remember(&path);
        self.wallet = Some(w);
        self.after_login(ui, !restore)
    }

    fn unlock(&mut self, ui: &mut Ui, last: &Path) -> Result<(), Quit> {
        let path = self.ask_path(ui, last)?;
        self.unlock_file(ui, &path, false)
    }

    /// Войти в файл кошелька: до 3 попыток пароля. `quick` — пустой пароль значит «в меню».
    fn unlock_file(&mut self, ui: &mut Ui, path: &Path, quick: bool) -> Result<(), Quit> {
        let path = path.to_path_buf();
        if !path.exists() {
            println!("  ✘ Файла {} нет.", path.display());
            return Ok(());
        }
        let mut w = match self.open_wallet(&path) {
            Ok(w) => w,
            Err(e) => {
                println!("  ✘ {e}");
                return Ok(());
            }
        };
        for _ in 0..3 {
            let pass = ui.password(if quick { "Пароль (Enter — другой кошелёк или новый): " } else { "Пароль: " })?;
            if quick && pass.is_empty() {
                break;
            }
            let mut r = w.call(&format!("unlock {pass}"));
            if r.get("error") == "second_password" {
                let second = ui.password("Второй пароль: ")?;
                r = w.call(&format!("unlock2 {second}"));
            }
            if r.ok() {
                self.address = r.get("address");
                println!("  ✔ Вход выполнен. Адрес: {}", self.address);
                self.remember(&path);
                self.wallet = Some(w);
                return self.after_login(ui, false);
            }
            println!("  ✘ {}", r.text());
        }
        w.close("quit");
        Ok(())
    }

    /// Список кошельков устройства (J-079) — через программу кошелька, она владеет списком.
    fn wallet_list(&mut self, any: &Path) -> Vec<String> {
        let r = match self.wallet.as_mut() {
            Some(w) => w.call("wallets"),
            None => match self.open_wallet(any) {
                Ok(mut w) => {
                    let r = w.call("wallets");
                    w.close("quit");
                    r
                }
                Err(_) => return Vec::new(),
            },
        };
        items(&r.0, "wallets")
    }

    /// Кошельки с номерами `first`, `first+1`, …: номер выбирает кошелёк.
    fn print_wallets(list: &[String], first: usize) {
        for (i, w) in list.iter().enumerate() {
            let f = |k: &str| field(w, k).unwrap_or_default();
            let a = f("address");
            let short = format!("{}…{}", &a[..a.len().min(6)], &a[a.len().saturating_sub(4)..]);
            let mark = if f("current") == "true" { "▶" } else { " " };
            let sync = if f("sync") == "true" { "синхр. вкл" } else { "синхр. выкл" };
            let gone = if f("exists") == "true" { "" } else { "  (файла нет)" };
            // Имя подсвечено; в старой консоли Windows цветовые коды видны как мусор — там без цвета.
            let (on, off) = if cfg!(windows) { ("", "") } else { ("\x1b[1;36m", "\x1b[0m") };
            println!("  {mark} {:>2}) {on}{}{off}  {short}  [{sync}]{gone}", first + i, f("name"));
        }
    }

    /// После входа: записать кошелёк в список; если его там не было (вошли, а не создали
    /// здесь), — предложить синхронизацию с другим устройством (J-079).
    fn after_login(&mut self, ui: &mut Ui, created: bool) -> Result<(), Quit> {
        // Автозапуск своего узла (J-120): включён и кошелёк — оформленный узел → отвечать на проверки.
        // Узел следит за этим кошельком — уведомления «пришло», «созрело» (J-122).
        let watch = format!("watch {}", self.address);
        self.node.call(&watch);
        self.node.call("lang ru"); // лаунчер в терминале — по-русски
        let cmd = format!("node_status {}", self.address);
        if self.node_auto() && self.node.call(&cmd).get("registered") == "true" {
            self.node_on();
        }
        let list = self.wallet_list(Path::new(""));
        let known = list.iter().any(|w| field(w, "current").as_deref() == Some("true"));
        if known {
            return Ok(());
        }
        let name = ui.ask("Имя для этого кошелька (Enter — без имени): ")?;
        let r = self.wallet().call(&format!("wallet_add {name}"));
        say(&r, "Кошелёк добавлен в список.");
        if !created && ui.yes("Вы вошли в кошелёк, а не создали его. Он есть на другом устройстве? Синхронизировать с ним кошельки и имена?")? {
            self.device_sync(ui)?;
        }
        Ok(())
    }

    /// Долгая команда кошелька с бегущим значком.
    fn ticking(&mut self, cmd: &str, label: &str) -> Resp {
        use std::sync::atomic::{AtomicBool, Ordering};
        let done = std::sync::Arc::new(AtomicBool::new(false));
        let d2 = done.clone();
        let label = label.to_string();
        let ticker = std::thread::spawn(move || {
            let (frames, start) = (["◐", "◓", "◑", "◒"], std::time::Instant::now());
            let mut i = 0;
            while !d2.load(Ordering::Relaxed) {
                print!("\r  {} {label} {} с   ", frames[i % 4], start.elapsed().as_secs());
                let _ = std::io::stdout().flush();
                i += 1;
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            print!("\r{}\r", " ".repeat(70));
        });
        let r = self.wallet().call(cmd);
        done.store(true, Ordering::Relaxed);
        let _ = ticker.join();
        r
    }

    /// Синхронизация с другим устройством, где открыт этот же кошелёк (J-079).
    fn device_sync(&mut self, ui: &mut Ui) -> Result<(), Quit> {
        let mut r = self.wallet().call("sync_find 3");
        if r.ok() && items(&r.0, "devices").is_empty() {
            println!("  Другое устройство не найдено. Откройте Cynix на нём и войдите в этот же кошелёк.");
            r = self.ticking("sync_find 120", "Ищу устройство…");
        }
        if !r.ok() {
            println!("  ✘ {}", r.text());
            return Ok(());
        }
        let devices = items(&r.0, "devices");
        let Some(d) = devices.first() else {
            println!("  ✘ За 2 минуты устройство не появилось.");
            return Ok(());
        };
        let (id, name) = (field(d, "id").unwrap_or_default(), field(d, "name").unwrap_or_default());
        let waits = field(d, "wants_me").as_deref() == Some("true");
        let q = if waits { format!("Устройство «{name}» предлагает синхронизацию. Подтвердить?") } else { format!("Найдено устройство «{name}». Начать синхронизацию? (подтвердить нужно на обоих)") };
        if !ui.yes(&q)? {
            return Ok(());
        }
        let r = self.ticking(&format!("sync_start {id} 120"), &format!("Жду подтверждения на «{name}», затем соединяюсь…"));
        if !r.ok() {
            println!("  ✘ {}", r.text());
            return Ok(());
        }
        println!("  ✔ Соединились с «{}»: отправлено кошельков {}, новых получено {}, имён обновлено {}.", r.get("peer"), r.get("sent"), r.get("received"), r.get("renamed"));
        let got = items(&self.wallet().call("sync_items").0, "items");
        for it in got {
            let (n, name) = (field(&it, "n").unwrap_or_default(), field(&it, "name").unwrap_or_default());
            loop {
                let pass = ui.password(&format!("Пароль от кошелька «{name}» (Enter — пропустить): "))?;
                if pass.is_empty() {
                    break;
                }
                let r = self.wallet().call(&format!("sync_import {n} {pass}"));
                if r.ok() {
                    println!("  ✔ «{name}» {}", if r.get("already") == "true" { "уже есть на этом устройстве" } else { "добавлен" });
                    break;
                }
                println!("  ✘ {}", r.text());
            }
        }
        Ok(())
    }

    /// Меню «Кошельки»: 1–8 — действия, дальше номера кошельков (9 — первый). `true` — вышли из кошелька.
    fn wallets_menu(&mut self, ui: &mut Ui) -> Result<bool, Quit> {
        const FIRST: usize = 9;
        loop {
            let list = self.wallet_list(Path::new(""));
            println!("\n=== Кошельки ===");
            println!("  1) Создать новый      2) Добавить из файла     3) Восстановить по словам");
            println!("  4) Переименовать      5) Синхронизация вкл/выкл  6) Убрать из списка");
            println!("  7) Синхронизировать с другим устройством");
            println!("  8) Выйти из кошелька  0) Назад");
            println!("  Кошельки — номер, чтобы открыть (▶ — открыт сейчас):");
            Self::print_wallets(&list, FIRST);
            let a = ui.ask("Выбор: ")?;
            let pick = |s: &str| s.parse::<usize>().ok().and_then(|k| k.checked_sub(FIRST)).and_then(|k| list.get(k).map(|w| (k + 1, w.clone())));
            match a.as_str() {
                "0" | "" => return Ok(false),
                "1" => self.add_wallet(ui, "new")?,
                "2" => self.add_wallet(ui, "file")?,
                "3" => self.add_wallet(ui, "words")?,
                "7" => self.device_sync(ui)?,
                "8" => {
                    if self.miner.call("stats").get("running") == "true" && ui.yes("Майнинг идёт на этот кошелёк. Остановить?")? {
                        self.miner.call("stop");
                    }
                    if let Some(w) = self.wallet.take() {
                        w.close("quit");
                    }
                    println!("  ✔ Вы вышли из кошелька.");
                    return Ok(true);
                }
                c @ ("4" | "5" | "6") => {
                    let Some((n, w)) = pick(&ui.ask(&format!("Номер кошелька ({FIRST}…): "))?) else {
                        println!("  Нет такого кошелька.");
                        continue;
                    };
                    let r = match c {
                        "4" => {
                            let name = ui.ask("Новое имя: ")?;
                            self.wallet().call(&format!("wallet_rename {n} {name}"))
                        }
                        "5" => {
                            let on = field(&w, "sync").as_deref() != Some("true");
                            self.wallet().call(&format!("wallet_sync {n} {}", if on { "on" } else { "off" }))
                        }
                        _ => self.wallet().call(&format!("wallet_remove {n}")),
                    };
                    say(&r, "Готово.");
                }
                other => match pick(other) {
                    Some((_, w)) if field(&w, "current").as_deref() == Some("true") => println!("  Этот кошелёк уже открыт."),
                    Some((_, w)) => {
                        println!("\nКошелёк «{}»", field(&w, "name").unwrap_or_default());
                        self.add_wallet(ui, &field(&w, "path").unwrap_or_default())?;
                    }
                    None => println!("  Нет такого пункта."),
                },
            }
        }
    }

    /// Открыть другой кошелёк (путь), создать (`new`), добавить из файла (`file`) или по словам (`words`):
    /// он попадает в список и становится открытым. Не вышло — остаётся прежний.
    fn add_wallet(&mut self, ui: &mut Ui, how: &str) -> Result<(), Quit> {
        let old = self.wallet.take();
        let res = match how {
            "new" => self.create(ui, false),
            "words" => self.create(ui, true),
            "file" => {
                let last = self.last_wallet();
                self.unlock(ui, &last)
            }
            path => self.unlock_file(ui, Path::new(path), false),
        };
        match (self.wallet.is_some(), old) {
            (true, Some(o)) => {
                o.close("quit");
                if self.miner.call("stats").get("running") == "true" {
                    println!("  Майнинг идёт на прежний кошелёк — чтобы майнить на этот, выключите и включите его.");
                }
            }
            (false, o) => self.wallet = o,
            (true, None) => {}
        }
        res
    }

    /// Рынок (SPEC 4.5): 1–3 — действия, дальше номера предложений (4 — первое).
    fn market_menu(&mut self, ui: &mut Ui) -> Result<(), Quit> {
        const FIRST: usize = 4;
        loop {
            let r = self.wallet().call("market");
            if !r.ok() {
                println!("  ✘ {}", r.text());
                return Ok(());
            }
            let list = items(&r.0, "offers");
            println!("\n=== Рынок ===");
            println!("  1) Продаю — новое предложение   2) Куплю — новое предложение   3) Обновить   0) Назад");
            if list.is_empty() {
                println!("  Предложений пока нет.");
            }
            for (i, o) in list.iter().enumerate() {
                let f = |k: &str| field(o, k).unwrap_or_default();
                let kind = if f("kind") == "sell" { "продаю" } else { "куплю " };
                let state = match (f("role").as_str(), f("taken") == "true") {
                    _ if f("pending") == "true" => "ждёт блока",
                    ("owner", false) => "ваше",
                    ("owner" | "taker", true) => "ваша сделка",
                    (_, true) => "идёт сделка",
                    _ => "",
                };
                let text: String = f("text").chars().take(50).collect();
                println!("  {:>2}) {kind} {:>12} NXC  {text}  {state}", FIRST + i, f("amount_nxc"));
            }
            let a = ui.ask("Выбор: ")?;
            match a.as_str() {
                "0" | "" => return Ok(()),
                "3" => {}
                "1" | "2" => {
                    let kind = if a == "1" { "sell" } else { "buy" };
                    println!("  Сумма замораживается до конца сделки — в сделке можно передать не больше. Плюс залог автора; он вернётся, если предложение снято или сделка закрыта по согласию. Принявшему залог не нужен.");
                    let sum = ui.ask("  Сумма NXC: ")?;
                    let text = ui.ask("  Текст предложения (до 500 байт): ")?;
                    self.market_send(&format!("offer_open {kind} {sum} {text}"));
                }
                other => {
                    let Some(o) = other.parse::<usize>().ok().and_then(|k| k.checked_sub(FIRST)).and_then(|k| list.get(k)) else {
                        println!("  Нет такого пункта.");
                        continue;
                    };
                    self.offer_screen(ui, o)?;
                }
            }
        }
    }

    /// Действие рынка: в тестовой сети кошелёк сам находит лёгкий блок (J-087) — ждём с бегущим значком.
    fn market_send(&mut self, cmd: &str) {
        let r = self.ticking(cmd, "Записываю в сеть… (через 5 с кошелёк сам ищет лёгкий блок)");
        if !r.ok() {
            println!("  ✘ {}", r.text());
        } else if r.get("how").is_empty() {
            println!("  ✔ Отправлено — запишется в следующем блоке. Комиссия {} NXC.", r.get("fee_nxc"));
        } else {
            let how = if r.get("how") == "light" { "лёгкий блок нашёл ваш кошелёк" } else { "записал обычный блок майнера" };
            println!("  ✔ Записано за {} с — {how}. Комиссия {} NXC.", r.get("seconds"), r.get("fee_nxc"));
        }
    }

    fn offer_screen(&mut self, ui: &mut Ui, o: &str) -> Result<(), Quit> {
        let f = |k: &str| field(o, k).unwrap_or_default();
        let (id, role, taken) = (f("id"), f("role"), f("taken") == "true");
        println!("\n  {} {} NXC, залог {} NXC", if f("kind") == "sell" { "Продаю" } else { "Куплю" }, f("amount_nxc"), f("bond_nxc"));
        println!("  {}", f("text"));
        // Срок — временем: непринятое предложение живёт 2 суток, начатая сделка — 7 (по блокам сети).
        let secs: u64 = f("secs_left").parse().unwrap_or(0);
        let left = if secs >= 86_400 { format!("{} сут {} ч", secs / 86_400, secs % 86_400 / 3600) } else { format!("{} ч {} мин", secs / 3600, secs % 3600 / 60) };
        let what = if taken { "сделка закроется сама через" } else { "предложение снимется само через" };
        println!("  Автор: {}  ·  {what} ~{left}", f("owner"));
        if f("pending") == "true" {
            println!("  Предложение ещё не в блоке: его запишет следующий блок майнера. Узел на сервере не майнит — включите майнинг (пункт 2), если блоков долго нет.");
            return ui.pause();
        }
        match (role.as_str(), taken) {
            ("owner", false) => {
                if ui.yes("  Снять предложение? Монеты и залог вернутся")? {
                    self.market_send(&format!("offer_cancel {id}"));
                }
            }
            ("", false) => {
                if ui.yes("  Купить? Монеты не нужны: продавец получит уведомление и подтвердит")? {
                    self.market_send(&format!("offer_take {id}"));
                    // Ключ чата — сразу, чтобы продавец мог ответить (подтверждение идёт через чат).
                    self.wallet().call(&format!("chat_read {id}"));
                }
            }
            ("owner" | "taker", true) => self.deal_steps(ui, o)?,
            _ => ui.pause()?,
        }
        Ok(())
    }

    /// Шаги сделки (J-091): покупатель хочет купить → продавец подтверждает → покупатель выполняет
    /// условия и жмёт «сделал» → продавец «да» — монеты уходят; «нет» — чат. Заблокирована только сумма сделки.
    fn deal_steps(&mut self, ui: &mut Ui, o: &str) -> Result<(), Quit> {
        const ACCEPT: &str = "#cynix:accept#";
        const PAID: &str = "#cynix:paid#";
        let f = |k: &str| field(o, k).unwrap_or_default();
        let (id, owner, amount) = (f("id"), f("role") == "owner", f("amount_nxc"));
        let buyer_done = field(o, "vote_taker").is_some_and(|v| v != "null");
        let r = self.wallet().call(&format!("chat_read {id}"));
        let msgs = items(&r.0, "messages");
        let said = |who: &str, what: &str| msgs.iter().any(|m| field(m, "from").as_deref() == Some(who) && field(m, "text").as_deref() == Some(what));
        if owner {
            if buyer_done {
                println!("  Покупатель сообщает, что выполнил ваши условия: «{}».", f("text"));
                if ui.yes(&format!("  Вы получили то, что просили? Да — ему уйдут {amount} NXC"))? {
                    self.market_send(&format!("deal_done {id} {amount}"));
                } else {
                    println!("  Монеты сделки остаются заблокированными. Обсудите в чате.");
                    self.deal_chat(ui, &id)?;
                }
            } else if !said("me", ACCEPT) {
                println!("  Покупатель хочет купить.");
                if ui.yes("  Подтвердить? Он увидит ваши условия и выполнит их")? {
                    say(&self.wallet().call(&format!("chat_send {id} {ACCEPT}")), "Подтверждено — ждём, пока покупатель выполнит условия.");
                } else if ui.yes("  Открыть чат с покупателем?")? {
                    self.deal_chat(ui, &id)?;
                }
            } else {
                println!("  Вы подтвердили покупателя. Ждём, пока он выполнит условия и нажмёт «сделал».");
                if ui.yes("  Открыть чат?")? {
                    self.deal_chat(ui, &id)?;
                }
            }
        } else if buyer_done {
            println!("  Вы сообщили, что выполнили условия. Ждём, пока продавец подтвердит — тогда вам уйдут {amount} NXC.");
            if ui.yes("  Открыть чат?")? {
                self.deal_chat(ui, &id)?;
            }
        } else if said("peer", ACCEPT) {
            println!("  Продавец подтвердил. Его условия: «{}».", f("text"));
            if ui.yes("  Вы выполнили условия?")? {
                self.market_send(&format!("deal_done {id} {amount}"));
                self.wallet().call(&format!("chat_send {id} {PAID}"));
            } else if ui.yes("  Открыть чат с продавцом?")? {
                self.deal_chat(ui, &id)?;
            }
        } else {
            println!("  Ждём, пока продавец подтвердит вашу покупку (ему пришло уведомление).");
            if ui.yes("  Открыть чат?")? {
                self.deal_chat(ui, &id)?;
            }
        }
        Ok(())
    }

    /// Чат сделки (J-084): Enter — обновить, текст — отправить, 0 — выйти.
    fn deal_chat(&mut self, ui: &mut Ui, id: &str) -> Result<(), Quit> {
        let mut shown = 0;
        let mut cmd = format!("chat_read {id}");
        println!("  Чат сделки. Сообщения зашифрованы, узлы их не читают и хранят до 7 дней (чем длиннее переписка, тем меньше). Enter — обновить, 0 — выйти.");
        loop {
            let r = self.wallet().call(&cmd);
            if !r.ok() {
                println!("  ✘ {}", r.text());
            } else {
                let msgs = items(&r.0, "messages");
                for m in msgs.iter().skip(shown).filter(|m| !field(m, "text").unwrap_or_default().starts_with("#cynix:")) {
                    let who = if field(m, "from").as_deref() == Some("me") { "Вы" } else { "Собеседник" };
                    println!("  {who}: {}", field(m, "text").unwrap_or_default());
                }
                shown = msgs.len();
                if r.get("peer_online") != "true" {
                    println!("  (собеседник ещё не заходил в кошелёк после начала сделки — написать пока нельзя)");
                }
            }
            let line = ui.ask("  > ")?;
            if line == "0" {
                return Ok(());
            }
            cmd = if line.is_empty() { format!("chat_read {id}") } else { format!("chat_send {id} {line}") };
        }
    }

    fn wallet(&mut self) -> &mut App {
        self.wallet.as_mut().expect("вход выполнен")
    }

    /// Строка состояния над главным меню.
    fn header(&mut self) -> String {
        let n = self.node.call("status");
        let b = self.wallet().call("balance");
        let m = self.miner.call("stats");
        let mining = if m.get("running") == "true" { format!("{} хеш/с, блоков {}", m.get("hashrate"), m.get("blocks_found")) } else { "выключен".into() };
        let sync = if n.get("syncing") == "true" { " (догоняет сеть)" } else { "" };
        let maturing = if b.get("maturing") != "0" && b.ok() { format!(" (+{} созревает)", b.get("maturing_nxc")) } else { String::new() };
        if b.ok() && b.get("just_matured") != "0" && !b.get("just_matured").is_empty() {
            println!("  💰 Созрело {} NXC — награды за блоки теперь можно тратить.", b.get("just_matured_nxc"));
        }
        // Высота сети — в меню «Узел»; здесь то, что важно человеку: сколько заблокировано на рынке.
        format!(
            "Баланс: {} NXC{maturing} | Заблокировано: {} NXC | Пиров: {}{sync} | Узлов сети: {} | Майнинг: {mining}",
            if b.ok() { b.get("balance_nxc") } else { "?".into() },
            if b.ok() { b.get("locked_nxc") } else { "?".into() },
            n.get("peers"),
            n.get("nodes")
        )
    }

    /// «Cynix 0.1.2-testnet — тестовая сеть»: сразу видно версию и что монеты тестовые.
    fn title(net: &str) -> String {
        let what = match net {
            "mainnet" => "ОСНОВНАЯ сеть",
            "testnet" => "тестовая сеть",
            "regtest" => "локальная сеть для проверок",
            _ => net,
        };
        format!("Cynix {} — {what}", env!("CARGO_PKG_VERSION"))
    }

    /// Уведомления рынка над главным меню (J-091): кто хочет купить, кто выполнил условия.
    fn notices(&mut self) {
        let r = self.wallet().call("market");
        for o in items(&r.0, "offers") {
            let f = |k: &str| field(&o, k).unwrap_or_default();
            let buyer_done = f("vote_taker") != "null" && !f("vote_taker").is_empty();
            match (f("role").as_str(), f("taken") == "true", buyer_done) {
                ("owner", true, false) => println!("  🔔 Покупатель хочет купить: «{}» — откройте Рынок (5)", f("text")),
                ("owner", true, true) => println!("  🔔 Покупатель выполнил условия: «{}» — подтвердите в Рынке (5)", f("text")),
                _ => {}
            }
        }
    }

    fn main_menu(&mut self, ui: &mut Ui) -> Result<bool, Quit> {
        loop {
            println!("\n{}", self.header());
            self.notices();
            match ui.menu(&format!("Главное меню · {}", Self::title(&self.net)), &[("1", "Баланс и перевод"), ("2", "Майнинг"), ("3", "Узел"), ("4", "Кошельки: открыть, создать, выйти, синхронизация"), ("5", "Рынок: предложения и сделки"), ("0", "Закрыть программу")])?.as_str() {
                "5" => self.market_menu(ui)?,
                "1" => self.wallet_menu(ui)?,
                "2" => self.mining_menu(ui)?,
                "3" => self.node_menu(ui)?,
                "4" => {
                    if self.wallets_menu(ui)? {
                        return Ok(true);
                    }
                }
                _ => return Ok(false),
            }
        }
    }

    fn wallet_menu(&mut self, ui: &mut Ui) -> Result<(), Quit> {
        loop {
            match ui.menu("Кошелёк", &[("1", "Баланс и адрес"), ("2", "Отправить NXC"), ("0", "Назад")])?.as_str() {
                "1" => {
                    let r = self.wallet().call("balance");
                    println!("  Адрес для получения: {}", self.address);
                    if r.ok() {
                        println!("  Баланс: {} NXC (высота сети {})", r.get("balance_nxc"), r.get("height"));
                        if r.get("maturing") != "0" {
                            let left = r.get("unlock_height").parse::<u64>().unwrap_or(0).saturating_sub(r.get("height").parse().unwrap_or(0));
                            println!("  Созревает: {} NXC — награда за найденные блоки. Ближайшая станет доступна через {left} блоков.", r.get("maturing_nxc"));
                        }
                    } else {
                        println!("  ✘ {}", r.text());
                    }
                    ui.pause()?;
                }
                "2" => self.send(ui)?,
                _ => return Ok(()),
            }
        }
    }

    fn send(&mut self, ui: &mut Ui) -> Result<(), Quit> {
        let to = ui.ask("Адрес получателя (M1…, пусто — отмена): ")?;
        if to.is_empty() {
            return Ok(());
        }
        let amount = ui.ask("Сумма NXC (например 1.5): ")?;
        let f = self.wallet().call(&format!("fee {to} {amount}"));
        if !f.ok() {
            println!("  ✘ {}", f.text());
            return ui.pause();
        }
        // В сети с лёгкими блоками перевод всегда быстрый: не ждёт майнеров (SPEC 3.7, J-066).
        if f.get("fee_fast") != "0" && !f.get("fee_fast").is_empty() {
            println!("  Отправить {amount} NXC на {to}\n  Комиссия {} NXC (если долго нет майнеров — кошелёк сам запишет перевод). Сейчас на балансе {} NXC.", f.get("fee_fast_nxc"), f.get("balance_nxc"));
            if ui.yes("Отправить?")? {
                let r = self.fast_call(&to, &amount);
                Self::report_fast(&r);
            } else {
                println!("  Отменено.");
            }
            return ui.pause();
        }
        println!("  Отправить {amount} NXC на {to}\n  Комиссия {} NXC. Сейчас на балансе {} NXC.", f.get("fee_nxc"), f.get("balance_nxc"));
        if ui.yes("Отправить?")? {
            let r = self.wallet().call(&format!("send {to} {amount} {}", f.get("fee_nxc").replace(' ', "")));
            say(&r, &format!("Отправлено. Перевод попадёт в ближайший блок. Номер: {}", r.get("tx")));
        } else {
            println!("  Отменено.");
        }
        ui.pause()
    }

    /// Быстрый перевод с «часами» на экране, пока кошелёк ждёт блок или ищет лёгкий блок.
    fn fast_call(&mut self, to: &str, amount: &str) -> Resp {
        use std::sync::atomic::{AtomicBool, Ordering};
        let done = std::sync::Arc::new(AtomicBool::new(false));
        let d2 = done.clone();
        let ticker = std::thread::spawn(move || {
            let (frames, start) = (["◐", "◓", "◑", "◒"], std::time::Instant::now());
            let mut i = 0;
            while !d2.load(Ordering::Relaxed) {
                let s = start.elapsed().as_secs();
                let what = if s < 5 { "ждём майнеров" } else { "ищем лёгкий блок сами" };
                print!("\r  {} Отправляется… {s} с ({what})   ", frames[i % 4]);
                let _ = std::io::stdout().flush();
                i += 1;
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            print!("\r{}\r", " ".repeat(60));
        });
        let r = self.wallet().call(&format!("send_fast {to} {amount}"));
        done.store(true, Ordering::Relaxed);
        let _ = ticker.join();
        r
    }

    fn report_fast(r: &Resp) {
        if r.ok() {
            let how = if r.get("how") == "light" { "лёгкий блок нашёл ваш кошелёк" } else { "перевод забрал обычный блок майнера" };
            println!("  ✔ Отправлено за {} с — {how}. Комиссия {} NXC.", r.get("seconds"), r.get("fee_nxc"));
        } else {
            println!("  ✘ {}", r.text());
        }
    }

    fn mining_menu(&mut self, ui: &mut Ui) -> Result<(), Quit> {
        loop {
            let m = self.miner.call("stats");
            if m.get("running") == "true" {
                println!(
                    "\n  Майнинг идёт: {} хеш/с, потоков {}, найдено блоков {}, высота {}, алгоритм {}",
                    m.get("hashrate"),
                    m.get("threads"),
                    m.get("blocks_found"),
                    m.get("height"),
                    m.get("algo")
                );
            } else {
                let e = m.get("error");
                println!("\n  Майнинг выключен.{}", if e.is_empty() { String::new() } else { format!(" Последняя ошибка: {e}") });
            }
            match ui.menu("Майнинг (на процессоре)", &[("1", "Включить"), ("2", "Выключить"), ("3", "Обновить показатели"), ("0", "Назад")])?.as_str() {
                "1" => {
                    let max = self.miner.call("stats").get("max_threads");
                    let t = ui.ask(&format!("Сколько ядер занять [Enter — все{}]: ", if max.is_empty() { String::new() } else { format!(", {max}") }))?;
                    // Награда может идти на любой кошелёк (J-116), например на кошелёк-запас.
                    let to = ui.ask("Куда идут награды — адрес M1… [Enter — этот кошелёк]: ")?;
                    let to = if to.trim().is_empty() { self.address.clone() } else { to.trim().to_uppercase() };
                    let cmd = format!("start {to} {t}");
                    let r = self.miner.call(&cmd);
                    let maturity = nxc_launcher::params(&self.net).map_or(0, |p| p.coinbase_maturity);
                    say(&r, &format!("Майнинг включён: {} потоков. Можно выйти в меню — майнинг продолжится.", r.get("threads")));
                    if r.ok() {
                        println!("  Награда за найденный блок появится на балансе через {maturity} блоков — защита на случай отката сети.");
                    }
                }
                "2" => say(&self.miner.call("stop"), "Майнинг выключен."),
                "3" => {}
                _ => return Ok(()),
            }
        }
    }

    /// Файл-метка «запускать свой узел автоматически» (J-120).
    fn node_auto(&self) -> bool {
        self.dir.join("node_auto").exists()
    }

    /// Свой узел начинает отвечать на проверки ключом этого кошелька (J-120): ключ идёт от
    /// кошелька к узлу по каналу между своими программами, человеку не показывается.
    fn node_on(&mut self) -> bool {
        let s = self.wallet().call("node_secret");
        let secret = s.get("secret");
        !secret.is_empty() && self.node.call(&format!("node_key {secret}")).ok()
    }

    /// Строка состояния своего узла: не оформлен / оформляется / оформлен — с какого блока / работает.
    fn node_line(&mut self) -> String {
        let cmd = format!("node_status {}", self.address);
        let s = self.node.call(&cmd);
        let num = |k: &str| s.get(k).parse::<u64>().unwrap_or(0);
        let kind = if s.get("free") == "true" { "бесплатный" } else { "с залогом" };
        if s.get("registered") != "true" {
            return if s.get("pending") == "true" { "Ваш узел оформляется — ждёт записи в блок (обычно до минуты).".into() } else { "Узел не оформлен.".into() };
        }
        let (h, from) = (num("height"), num("eligible_from"));
        let on = s.get("has_key") == "true";
        if h + 1 < from {
            let secs = (from - h) * num("block_time_secs").max(1);
            return format!("Ваш узел оформлен ({kind}). Начнёт получать выплаты с блока {from} — подождите ~{} ч {} мин. {}", secs / 3600, secs % 3600 / 60, if on { "Включён." } else { "Сейчас выключен — включите (пункт 6)." });
        }
        if on {
            let proved = if s.get("proved_this_epoch") == "true" { "в эти сутки уже ответил на проверку" } else { "ждёт своей проверки" };
            format!("Ваш узел работает ({kind}): {proved}. Пропусков подряд: {}.", s.get("missed"))
        } else {
            format!("Ваш узел оформлен ({kind}), но выключен — не отвечает на проверки и не получает выплаты. Включите (пункт 6).")
        }
    }

    fn node_menu(&mut self, ui: &mut Ui) -> Result<(), Quit> {
        loop {
            println!("\n  {}", self.node_line());
            let auto = if self.node_auto() { "Автозапуск узла: вкл (выключить)" } else { "Автозапуск узла: выкл (включить)" };
            let bg_on = self.dir.join("background").exists();
            let bg = if bg_on { "Узел в фоне после закрытия: вкл (выключить)" } else { "Узел в фоне после закрытия: выкл (включить)" };
            let notify_on = self.node.call("notify status").get("notify") == "true";
            let nt = if notify_on { "Уведомления рабочего стола: вкл (выключить)" } else { "Уведомления рабочего стола: выкл (включить)" };
            match ui.menu("Узел", &[("1", "Состояние сети"), ("2", "Пиры"), ("3", "Держатели сети"), ("4", "Оформить узел (бесплатно или с залогом)"), ("5", "Снять узел"), ("6", "Включить мой узел"), ("7", "Выключить мой узел"), ("8", auto), ("9", bg), ("10", nt), ("0", "Назад")])?.as_str() {
                "9" => {
                    let f = self.dir.join("background");
                    if bg_on {
                        let _ = std::fs::remove_file(&f);
                        println!("  ✔ Выключено: узел будет закрываться вместе с программой.");
                        if self.node.is_service() && ui.yes("  Узел сейчас работает в фоне. Остановить его при выходе из программы?")? {
                            let _ = std::fs::write(self.dir.join("stop_service"), "1\n");
                        }
                    } else {
                        let _ = std::fs::write(&f, "1\n");
                        println!("  ✔ Включено: со следующего запуска узел работает в фоне и не закрывается вместе с программой.");
                    }
                }
                "10" => say(&self.node.call(if notify_on { "notify off" } else { "notify on" }), if notify_on { "Уведомления выключены." } else { "Уведомления включены: «пришло», «созрело» — даже когда программа закрыта (если узел в фоне)." }),
                "6" => say(&Resp(if self.node_on() { r#"{"ok":true}"#.into() } else { r#"{"ok":false,"text":"не удалось передать ключ узлу"}"#.into() }), "Узел включён: отвечает на проверки от имени этого кошелька."),
                "7" => say(&self.node.call("node_key_off"), "Узел выключен: на проверки не отвечает."),
                "8" => {
                    let f = self.dir.join("node_auto");
                    if self.node_auto() {
                        let _ = std::fs::remove_file(&f);
                        println!("  ✔ Автозапуск выключен.");
                    } else {
                        let _ = std::fs::write(&f, "1\n");
                        println!("  ✔ Автозапуск включён: после входа в кошелёк оформленный узел включится сам.");
                    }
                }
                "1" => {
                    let s = self.node.call("status");
                    println!("  Сеть: {}\n  Высота: {} (лучший пир: {})\n  Догоняет сеть: {}", s.get("network"), s.get("height"), s.get("best_peer_height"), if s.get("syncing") == "true" { "да" } else { "нет" });
                    println!("  Пиров: {}\n  Переводов ждут блока: {}\n  Работает: {} с", s.get("peers"), s.get("mempool"), s.get("uptime"));
                    ui.pause()?;
                }
                "2" => {
                    let r = self.node.call("peers");
                    let list = items(&r.0, "peers");
                    if list.is_empty() {
                        println!("  Пиров нет.");
                    }
                    for p in list {
                        println!("  {}  высота {}  {}", field(&p, "addr").unwrap_or_default(), field(&p, "height").unwrap_or_default(), if field(&p, "checked").as_deref() == Some("true") { "сверен" } else { "" });
                    }
                    ui.pause()?;
                }
                "3" => {
                    let r = self.node.call("nodes");
                    println!("  Держателей сети: {}\n  Получат выплату в эпоху {}: {}\n  Уже ответили на проверку: {}", r.get("nodes"), r.get("epoch"), r.get("paid_this_epoch"), r.get("proved_this_epoch"));
                    ui.pause()?;
                }
                "4" => {
                    println!("  Узел регистрируется на адрес этого кошелька: {}", self.address);
                    println!("  После оформления включите узел (пункт 6) или автозапуск (пункт 8) — тогда он отвечает на проверки и получает выплаты.");
                    println!("  1) Бесплатно — без залога; выплаты из малой доли (10%) пула узлов");
                    println!("  2) С залогом (10 наград за блок, вернётся при выходе) — выплаты из основной доли (90%)");
                    let kind = if ui.ask("Выбор [1/2]: ")? == "2" { "node_register" } else { "node_register_free" };
                    let payout = ui.ask("Адрес выплат [Enter — этот кошелёк]: ")?;
                    let q = if kind == "node_register" { "Залог спишется с этого кошелька. Регистрировать?" } else { "Зарегистрировать бесплатный узел (только комиссия)?" };
                    if ui.yes(q)? {
                        let cmd = if payout.is_empty() { kind.to_string() } else { format!("{kind} {} {payout}", self.address) };
                        say(&self.wallet().call(&cmd), "Регистрация отправлена: выплаты — со следующей эпохи (~сутки).");
                    }
                    ui.pause()?;
                }
                "5" => {
                    if ui.yes("Снять узел этого кошелька? Залог вернётся через ~7 суток.")? {
                        say(&self.wallet().call("node_exit"), "Выход отправлен.");
                    }
                    ui.pause()?;
                }
                _ => return Ok(()),
            }
        }
    }

    fn shutdown(mut self) {
        println!("Закрываю: майнер, кошелёк, узел…");
        self.core.miner.close("quit");
        if let Some(w) = self.wallet {
            w.close("quit");
        }
        // Фоновая служба (J-122) не останавливается, если не попросили остановить при выходе.
        if self.core.node.is_service() && self.core.dir.join("stop_service").exists() {
            let _ = std::fs::remove_file(self.core.dir.join("stop_service"));
            self.core.node.call("stop");
        }
        self.core.node.close("stop");
        println!("Готово.");
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("ошибка: {msg}");
    std::process::exit(1)
}

/// Вопрос при каждом запуске (J-082): терминал или окно. `--mode terminal|window` — без вопроса.
/// Окно (`cynix-app` рядом) запускается вместо меню; пока его нет — работаем в терминале.
fn choose_mode(bin: &Path, mode: Option<String>, args: &[String]) {
    let window = bin.join(format!("cynix-app{}", std::env::consts::EXE_SUFFIX));
    let mode = mode.unwrap_or_else(|| {
        // Запустили двойным щелчком (J-129): терминала нет, вопрос никто не увидит — сразу окно.
        if !std::io::stdin().is_terminal() && !std::io::stdout().is_terminal() && window.exists() {
            return "window".into();
        }
        println!("Cynix — how do you want to run it?");
        println!("  1) Terminal — no graphical interface (for example, on a server)");
        println!("  2) Graphical interface");
        print!("Choice [1]: ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        if line.trim() == "2" { "window".into() } else { "terminal".into() }
    });
    if mode != "window" {
        return;
    }
    if !window.exists() {
        println!("The graphical interface is not ready yet — starting the terminal version.");
        return;
    }
    match std::process::Command::new(&window).args(args).status() {
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(e) => println!("cannot start the window ({e}) — starting the terminal version."),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let bin = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
    choose_mode(&bin, get("--mode"), &args);
    let core = Core::start(&args, bin, &mut |m| println!("{m}")).unwrap_or_else(|e| fail(&e));
    let mut l = Launcher { core, wallet: None, address: String::new() };
    let mut ui = Ui { lines: std::io::stdin().lock().lines() };
    // Вход → главное меню → «выйти из кошелька» возвращает ко входу.
    while let Ok(true) = l.login(&mut ui) {
        match l.main_menu(&mut ui) {
            Ok(true) => {}
            Ok(false) | Err(Quit) => break,
        }
    }
    l.shutdown();
}
