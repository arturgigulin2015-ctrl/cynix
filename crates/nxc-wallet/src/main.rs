//! Кошелёк в командной строке (J-043) — для тестовой сети; приложение будет вызывать то же ядро.
//!
//! ```text
//! nxc-wallet new      --file W [--net testnet] [--words24] [--two-passwords|--both-passwords] [--show-passwords]  новые 12 (или 24) слов; любой из двух паролей / нужны оба
//! nxc-wallet repass   --file W [--two-passwords|--both-passwords] [--show-passwords]  сменить пароли файла
//! nxc-wallet restore  --file W --words "…"               восстановить по словам
//! nxc-wallet address  --file W
//! nxc-wallet balance  --file W --node host:port [--socks 127.0.0.1:9050]
//! nxc-wallet send     --file W --node host:port --to m1… --amount 1.5 [--fee 0.0001] [--memo "…"]
//! nxc-wallet node-register --file W --node host:port --node-key m1… [--payout m1…]
//! nxc-wallet node-exit     --file W --node host:port --node-key m1…
//! nxc-wallet --app    --file W --node host:port         команды по строкам (docs/APP.md)
//! ```
//! Ключ узла (`--node-key`) — адрес отдельного кошелька, слова которого лежат на сервере узла
//! (`nxc-node --node-key файл`). Залог платит этот кошелёк, выплаты идут на `--payout`
//! (по умолчанию — сюда же). Ключу узла нужно немного монет на комиссии ежедневных ответов.
//! Файл кошелька зашифрован паролем (J-045): Argon2id + ChaCha20-Poly1305. Пароль спрашивается
//! без показа на экране; для скриптов и узла — переменная `NXC_WALLET_PASSWORD`.
//! Старые открытые файлы читаются только в тестовых сетях.

use std::process::exit;

use nxc_consensus::Params;
use nxc_consensus::amount::{format_atoms, parse_amount};
use nxc_consensus::params::{REGTEST, TESTNET};
use nxc_crypto::wallet_keys::{new_mnemonic, parse_address};
use nxc_chain::NodeOp;
use nxc_wallet::{NodeClient, app_mode, Wallet, keystore, read_words};

fn fail(msg: &str) -> ! {
    eprintln!("ошибка: {msg}");
    exit(1)
}

/// Новый пароль: из `NXC_WALLET_PASSWORD` или дважды с клавиатуры, не короче 8 символов.
fn new_password() -> String {
    new_password_as("NXC_WALLET_PASSWORD", "Придумайте пароль (не короче 8 символов): ")
}

fn read_secret(prompt: &str) -> String {
    nxc_wallet::prompt_secret(prompt).unwrap_or_else(|e| fail(&e.to_string()))
}

fn new_password_as(env: &str, prompt: &str) -> String {
    if let Ok(p) = std::env::var(env) {
        return p;
    }
    let a = read_secret(prompt);
    if a.chars().count() < 8 {
        fail("пароль короче 8 символов");
    }
    let b = read_secret("Повторите пароль: ");
    if a != b {
        fail("пароли не совпали");
    }
    a
}

/// Зашифровать слова паролями по флагам (J-115): `--two-passwords` — открывает ЛЮБОЙ из двух;
/// `--both-passwords` — нужны ОБА (J-109); без флага — один пароль.
fn protect(words: &str, args: &[String]) -> Vec<u8> {
    let has = |f: &str| args.iter().any(|a| a == f);
    if has("--two-passwords") || has("--both-passwords") {
        let first = new_password();
        let second = new_password_as("NXC_WALLET_PASSWORD2", "Придумайте ВТОРОЙ пароль (не короче 8 символов): ");
        if first == second {
            fail("второй пароль должен отличаться от первого");
        }
        if has("--both-passwords") { keystore::encrypt_two(words, &first, &second) } else { keystore::encrypt_either(words, &first, &second) }
    } else {
        keystore::encrypt(words, &new_password())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let need = |name: &str| get(name).unwrap_or_else(|| fail(&format!("нужен {name}")));
    let p: Params = match get("--net").as_deref() {
        Some("mainnet") => nxc_consensus::params::MAINNET.clone(),
        Some("regtest") => REGTEST.clone(),
        _ => TESTNET.clone(),
    };
    let file = if args.first().is_some_and(|a| a == "check") { String::new() } else { need("--file") };
    if args.iter().any(|a| a == "--app") {
        app_mode::run(p, file, get("--node"), get("--socks"), get("--list"));
        return;
    }
    let save = |words: &str| {
        use std::io::Write;
        // Сначала пароли, потом файл: если пароль не совпал или ввод прервали, пустой файл
        // не остаётся (J-111 — пустой fund.nxcw мешал создать кошелёк заново).
        let bytes = protect(words, &args);
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o
            .open(&file)
            .unwrap_or_else(|e| fail(&format!("не создать {file} (уже есть?): {e}")));
        f.write_all(&bytes).unwrap_or_else(|e| fail(&e.to_string()));
    };
    let load = || {
        let (words, encrypted) = read_words(&file).unwrap_or_else(|e| fail(&e));
        if !encrypted && p.name == "mainnet" {
            fail("файл кошелька не зашифрован — в mainnet нельзя; восстановите кошелёк по словам заново");
        }
        Wallet::from_words(&p, &words, "", 0, 0).unwrap_or_else(|e| fail(&format!("слова в файле испорчены: {e:?}")))
    };
    let node = || NodeClient::connect(&p, &need("--node"), get("--socks").as_deref()).unwrap_or_else(|e| fail(&format!("узел недоступен: {e}")));

    match args.first().map(String::as_str) {
        Some("new") => {
            let words = if args.iter().any(|a| a == "--words24") { nxc_crypto::wallet_keys::new_mnemonic_24() } else { new_mnemonic() };
            let w = Wallet::from_words(&p, &words, "", 0, 0).expect("новые слова верны");
            save(&words);
            println!("Ваши {} слов — ЗАПИШИТЕ НА БУМАГЕ, без них деньги не вернуть:\n\n  {words}\n", words.split(' ').count());
            println!("Адрес: {}", w.address.to_uppercase());
        }
        Some("restore") => {
            let words = need("--words");
            let w = Wallet::from_words(&p, &words, "", 0, 0).unwrap_or_else(|e| fail(&format!("слова не подходят: {e:?}")));
            save(&words);
            println!("Восстановлен. Адрес: {}", w.address.to_uppercase());
        }
        // Сменить пароли файла (J-115): открыть старыми, записать новыми; старый файл — рядом, `.old`.
        Some("repass") => {
            let data = std::fs::read(&file).unwrap_or_else(|e| fail(&format!("не прочитать {file}: {e}")));
            let words = if keystore::needs_two(&data) {
                let first = read_secret("Нынешний первый пароль: ");
                let second = read_secret("Нынешний второй пароль: ");
                keystore::decrypt_two(&data, &first, &second)
            } else {
                keystore::decrypt(&data, &read_secret("Нынешний пароль: "))
            }
            .unwrap_or_else(|_| fail("неверный пароль"));
            println!("Пароль верный. Теперь новые пароли.");
            let bytes = protect(&words, &args);
            let old = format!("{file}.old");
            std::fs::copy(&file, &old).unwrap_or_else(|e| fail(&format!("копия {old}: {e}")));
            let tmp = format!("{file}.tmp");
            std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, &file)).unwrap_or_else(|e| fail(&e.to_string()));
            println!("Пароли сменены. Старый файл сохранён: {old} — удалите его, когда проверите вход новыми паролями.");
        }
        // Проверить слова на бумаге: какой адрес они дают. Файл не читается, ничего не сохраняется.
        Some("check") => {
            let words = read_secret("Введите слова с бумаги через пробел: ").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
            let w = Wallet::from_words(&p, &words, "", 0, 0).unwrap_or_else(|e| fail(&format!("слова не подходят, в записи ошибка: {e:?}")));
            let got = w.address.to_uppercase();
            println!("\nАдрес по этим словам: {got}");
            if let Some(a) = get("--address") {
                println!("{}", if a.to_uppercase() == got { "СОВПАЛО: на бумаге верные слова." } else { "НЕ СОВПАЛО: это слова от другого кошелька!" });
            }
        }
        Some("address") => println!("{}", load().address.to_uppercase()),
        Some("balance") => {
            let w = load();
            let a = node().account(&w.public, 0).unwrap_or_else(|e| fail(&e.to_string()));
            println!("Адрес:   {}", w.address.to_uppercase());
            println!("Баланс:  {} NXC (высота сети {})", format_atoms(a.balance), a.height);
            if a.maturing > 0 {
                println!("Созревает: {} NXC — награды майнера; ближайшая станет доступна на высоте {}", format_atoms(a.maturing), a.unlock);
            }
        }
        Some("send") => {
            let w = load();
            let to = parse_address(&need("--to")).unwrap_or_else(|| fail("адрес получателя с ошибкой"));
            let amount = parse_amount(&need("--amount")).unwrap_or_else(|| fail("сумма непонятна (пример: 1.5)"));
            let mut n = node();
            let a = n.account(&w.public, amount).unwrap_or_else(|e| fail(&e.to_string()));
            let memo = get("--memo").unwrap_or_default().into_bytes();
            if memo.len() as u64 > p.max_memo_bytes {
                fail(&format!("записка длиннее {} байт", p.max_memo_bytes));
            }
            let least = a.fee.max(nxc_consensus::fee::min_fee_for_size(&p, nxc_chain::tx::TRANSFER_BASE_BYTES + memo.len() as u64));
            let fee = get("--fee").map_or(least, |f| parse_amount(&f).unwrap_or_else(|| fail("комиссия непонятна")));
            if amount.saturating_add(fee) > a.balance {
                fail(&format!("не хватает: нужно {} + комиссия {}, есть {}", format_atoms(amount), format_atoms(fee), format_atoms(a.balance)));
            }
            match n.send(w.transfer_memo(&p, to, amount, fee, a.nonce, memo)).unwrap_or_else(|e| fail(&e.to_string())) {
                Ok(()) => println!("Отправлено {} NXC, комиссия {} NXC. Перевод ждёт блока.", format_atoms(amount), format_atoms(fee)),
                Err(r) => fail(&format!("узел не принял перевод: {r}")),
            }
        }
        Some(cmd @ ("node-register" | "node-exit")) => {
            let w = load();
            let node_key = parse_address(&need("--node-key")).unwrap_or_else(|| fail("адрес ключа узла с ошибкой"));
            let op = if cmd == "node-register" {
                let payout = get("--payout").map_or(w.public, |a| parse_address(&a).unwrap_or_else(|| fail("адрес выплат с ошибкой")));
                NodeOp::Register { node_key, payout }
            } else {
                NodeOp::Exit { node_key }
            };
            let mut n = node();
            let a = n.account(&w.public, 0).unwrap_or_else(|e| fail(&e.to_string()));
            match n.send(w.node_tx(&p, op, a.nonce)).unwrap_or_else(|e| fail(&e.to_string())) {
                Ok(()) if cmd == "node-register" => println!("Регистрация отправлена: залог снимется с баланса, выплаты — со следующей эпохи (~сутки)."),
                Ok(()) => println!("Выход отправлен: залог вернётся через ~7 суток."),
                Err(r) => fail(&format!("узел не принял: {r}")),
            }
        }
        _ => fail("команды: new, restore, address, balance, send, node-register, node-exit (см. начало main.rs)"),
    }
}
