//! Кошелёк в командной строке (J-043) — для тестовой сети; приложение будет вызывать то же ядро.
//!
//! ```text
//! nxc-wallet new      --file W [--net testnet]           новые 12 слов и адрес
//! nxc-wallet restore  --file W --words "…"               восстановить по словам
//! nxc-wallet address  --file W
//! nxc-wallet balance  --file W --node host:port [--socks 127.0.0.1:9050]
//! nxc-wallet send     --file W --node host:port --to m1… --amount 1.5 [--fee 0.0001]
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

mod app_mode;

use std::process::exit;

use nxc_consensus::Params;
use nxc_consensus::amount::{format_atoms, parse_amount};
use nxc_consensus::params::{REGTEST, TESTNET};
use nxc_crypto::wallet_keys::{new_mnemonic, parse_address};
use nxc_chain::NodeOp;
use nxc_wallet::{NodeClient, Wallet, keystore, read_words};

fn fail(msg: &str) -> ! {
    eprintln!("ошибка: {msg}");
    exit(1)
}

/// Новый пароль: из `NXC_WALLET_PASSWORD` или дважды с клавиатуры, не короче 8 символов.
fn new_password() -> String {
    if let Ok(p) = std::env::var("NXC_WALLET_PASSWORD") {
        return p;
    }
    let a = rpassword::prompt_password("Придумайте пароль (не короче 8 символов): ").unwrap_or_else(|e| fail(&e.to_string()));
    if a.chars().count() < 8 {
        fail("пароль короче 8 символов");
    }
    let b = rpassword::prompt_password("Повторите пароль: ").unwrap_or_else(|e| fail(&e.to_string()));
    if a != b {
        fail("пароли не совпали");
    }
    a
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
    let file = need("--file");
    if args.iter().any(|a| a == "--app") {
        app_mode::run(p, file, get("--node"), get("--socks"), get("--list"));
        return;
    }
    let save = |words: &str| {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o
            .open(&file)
            .unwrap_or_else(|e| fail(&format!("не создать {file} (уже есть?): {e}")));
        f.write_all(&keystore::encrypt(words, &new_password())).unwrap_or_else(|e| fail(&e.to_string()));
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
            let words = new_mnemonic();
            let w = Wallet::from_words(&p, &words, "", 0, 0).expect("новые слова верны");
            save(&words);
            println!("Ваши 12 слов — ЗАПИШИТЕ НА БУМАГЕ, без них деньги не вернуть:\n\n  {words}\n");
            println!("Адрес: {}", w.address.to_uppercase());
        }
        Some("restore") => {
            let words = need("--words");
            let w = Wallet::from_words(&p, &words, "", 0, 0).unwrap_or_else(|e| fail(&format!("слова не подходят: {e:?}")));
            save(&words);
            println!("Восстановлен. Адрес: {}", w.address.to_uppercase());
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
            let fee = get("--fee").map_or(a.fee, |f| parse_amount(&f).unwrap_or_else(|| fail("комиссия непонятна")));
            if amount.saturating_add(fee) > a.balance {
                fail(&format!("не хватает: нужно {} + комиссия {}, есть {}", format_atoms(amount), format_atoms(fee), format_atoms(a.balance)));
            }
            match n.send(w.transfer(&p, to, amount, fee, a.nonce)).unwrap_or_else(|e| fail(&e.to_string())) {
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
