//! Лаунчер Cynix в терминале (J-051, docs/APP.md). Запускаешь одну программу — она сама
//! запускает узел, кошелёк и майнер (режим `--app`) и ведёт по меню с номерами.
//!
//! ```text
//! nxc-launcher [--net regtest|testnet] [--dir ПАПКА] [--peer host:port]... [--listen host:port]
//! ```
//! Папка по умолчанию — `~/.cynix/<сеть>`: там цепь, журналы программ, кошелёк и `launcher.conf`
//! (путь последнего кошелька). Программы ищутся рядом с лаунчером.
//! В regtest узел работает с настоящей проверкой работы (`--pow`) и быстрыми часами —
//! так встроенный майнер находит блоки за секунды.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use nxc_launcher::{App, Resp, field, items};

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
            for (k, t) in items {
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
    net: String,
    dir: PathBuf,
    bin: PathBuf,
    node_addr: String,
    node: App,
    miner: App,
    wallet: Option<App>,
    address: String,
}

fn expand(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"))) {
        (Some(rest), Ok(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(p),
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
    fn conf(&self) -> PathBuf {
        self.dir.join("launcher.conf")
    }

    fn last_wallet(&self) -> PathBuf {
        std::fs::read_to_string(self.conf())
            .ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("wallet=").map(PathBuf::from)))
            .unwrap_or_else(|| self.dir.join("wallet.nxcw"))
    }

    fn remember(&self, path: &Path) {
        let _ = std::fs::write(self.conf(), format!("wallet={}\n", path.display()));
    }

    fn open_wallet(&mut self, path: &Path) -> Result<App, String> {
        let args = vec!["--net".into(), self.net.clone(), "--file".into(), path.display().to_string(), "--node".into(), self.node_addr.clone()];
        App::start(&self.bin.join(format!("nxc-wallet{}", std::env::consts::EXE_SUFFIX)), &args, &self.dir.join("wallet.log"))
    }

    /// Открыть окно выбора (zenity). `None` — окна нет (нет графики или программы) или отменили.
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
            let have = last.exists();
            let mut items = vec![("1", "Создать новый кошелёк"), ("2", "Войти в кошелёк (файл и пароль)"), ("3", "Восстановить кошелёк по 12 словам"), ("0", "Выход")];
            if !have {
                println!("\nКошелёк не найден ({}). Создайте новый или восстановите по словам.", last.display());
            } else {
                items[1].1 = "Войти в кошелёк";
            }
            match ui.menu(&format!("Cynix — сеть {}", self.net), &items)?.as_str() {
                "1" => self.create(ui, false)?,
                "3" => self.create(ui, true)?,
                "2" => self.unlock(ui, &last)?,
                _ => return Ok(false),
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
        Ok(())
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
            let r = w.call(&format!("unlock {pass}"));
            if r.ok() {
                self.address = r.get("address");
                println!("  ✔ Вход выполнен. Адрес: {}", self.address);
                self.remember(&path);
                self.wallet = Some(w);
                return Ok(());
            }
            println!("  ✘ {}", r.text());
        }
        w.close("quit");
        Ok(())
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
        format!(
            "Баланс: {} NXC{maturing} | Высота: {}{sync} | Пиров: {} | Узлов сети: {} | Майнинг: {mining}",
            if b.ok() { b.get("balance_nxc") } else { "?".into() },
            n.get("height"),
            n.get("peers"),
            n.get("nodes")
        )
    }

    fn main_menu(&mut self, ui: &mut Ui) -> Result<bool, Quit> {
        loop {
            println!("\n{}", self.header());
            match ui.menu("Главное меню", &[("1", "Кошелёк"), ("2", "Майнинг"), ("3", "Узел"), ("4", "Выйти из кошелька (сменить)"), ("0", "Закрыть программу")])?.as_str() {
                "1" => self.wallet_menu(ui)?,
                "2" => self.mining_menu(ui)?,
                "3" => self.node_menu(ui)?,
                "4" => {
                    if self.miner.call("stats").get("running") == "true" && ui.yes("Майнинг идёт на этот кошелёк. Остановить?")? {
                        self.miner.call("stop");
                    }
                    if let Some(w) = self.wallet.take() {
                        w.close("quit");
                    }
                    println!("  ✔ Вы вышли из кошелька.");
                    return Ok(true);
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
                    let r = self.miner.call(&format!("start {} {t}", self.address));
                    let maturity = if self.net == "regtest" { nxc_consensus::params::REGTEST.coinbase_maturity } else { nxc_consensus::params::TESTNET.coinbase_maturity };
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

    fn node_menu(&mut self, ui: &mut Ui) -> Result<(), Quit> {
        loop {
            match ui.menu("Узел", &[("1", "Состояние"), ("2", "Пиры"), ("3", "Держатели сети"), ("4", "Зарегистрировать узел (залог)"), ("5", "Снять узел"), ("0", "Назад")])?.as_str() {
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
                    println!("  Ключ узла — адрес отдельного кошелька, слова которого лежат на сервере узла (nxc-node --node-key).");
                    let key = ui.ask("Адрес ключа узла (пусто — отмена): ")?;
                    if key.is_empty() {
                        continue;
                    }
                    let payout = ui.ask("Адрес выплат [Enter — этот кошелёк]: ")?;
                    if ui.yes("Залог спишется с этого кошелька. Регистрировать?")? {
                        say(&self.wallet().call(&format!("node_register {key} {payout}")), "Регистрация отправлена: выплаты — со следующей эпохи (~сутки).");
                    }
                    ui.pause()?;
                }
                "5" => {
                    let key = ui.ask("Адрес ключа узла (пусто — отмена): ")?;
                    if !key.is_empty() && ui.yes("Снять узел? Залог вернётся через ~7 суток.")? {
                        say(&self.wallet().call(&format!("node_exit {key}")), "Выход отправлен.");
                    }
                    ui.pause()?;
                }
                _ => return Ok(()),
            }
        }
    }

    fn shutdown(self) {
        println!("Закрываю: майнер, кошелёк, узел…");
        self.miner.close("quit");
        if let Some(w) = self.wallet {
            w.close("quit");
        }
        self.node.close("stop");
        println!("Готово.");
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("ошибка: {msg}");
    std::process::exit(1)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let net = get("--net").unwrap_or_else(|| "regtest".into());
    if !matches!(net.as_str(), "regtest" | "testnet") {
        fail("сеть: regtest или testnet");
    }
    let dir = get("--dir").map_or_else(|| expand(&format!("~/.cynix/{net}")), |d| expand(&d));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| fail(&format!("папка {}: {e}", dir.display())));
    let bin = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
    let listen = get("--listen").unwrap_or_else(|| if net == "regtest" { "127.0.0.1:19400".into() } else { "0.0.0.0:9333".into() });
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
    println!("Cynix: запускаю узел (сеть {net}, папка {})…", dir.display());
    let node = App::start(&bin.join(format!("nxc-node{}", std::env::consts::EXE_SUFFIX)), &node_args, &dir.join("node.log")).unwrap_or_else(|e| fail(&e));
    let miner = App::start(&bin.join(format!("nxc-miner{}", std::env::consts::EXE_SUFFIX)), &["--net".into(), net.clone(), "--node".into(), node_addr.clone()], &dir.join("miner.log")).unwrap_or_else(|e| fail(&e));
    let mut l = Launcher { net, dir, bin, node_addr, node, miner, wallet: None, address: String::new() };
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
