//! Файл запуска из готовой сборки (J-082). Спрашивает по-английски, как работать:
//! 1 — в терминале (без графики, например на сервере): `programs/nxc-launcher --net testnet`;
//! 2 — с окном: `programs/cynix-app`, когда окно будет сделано.
//! `--mode terminal|window` — без вопроса (так будет запускать окно или служба на сервере).
//! Программы лежат отдельными файлами в `programs/`, чтобы обновление меняло только изменённые.
use std::io::Write;

fn main() {
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(std::path::Path::to_path_buf)).unwrap_or_default();
    // В сборке программы лежат в programs/; в папке разработчика (target/release) — рядом.
    let exe = |name: &str| {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        let packed = dir.join("programs").join(&file);
        if packed.exists() { packed } else { dir.join(file) }
    };
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mode = match args.iter().position(|a| a == "--mode") {
        Some(i) if i + 1 < args.len() => {
            let m = args.remove(i + 1);
            args.remove(i);
            m
        }
        _ => {
            println!("Cynix — how do you want to run it?");
            println!("  1) Terminal — no graphical interface (for example, on a server)");
            println!("  2) Graphical interface");
            print!("Choice [1]: ");
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            if line.trim() == "2" { "window".into() } else { "terminal".into() }
        }
    };
    let window = exe("cynix-app");
    let program = if mode == "window" && window.exists() {
        window
    } else {
        if mode == "window" {
            println!("The graphical interface is not ready yet — starting the terminal version.");
        }
        if !args.iter().any(|a| a == "--net") {
            args.splice(0..0, ["--net".to_string(), "testnet".to_string()]);
        }
        exe("nxc-launcher")
    };
    match std::process::Command::new(&program).args(&args).status() {
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("cannot start {}: {e}", program.display());
            std::process::exit(1);
        }
    }
}
