//! Файл запуска из готовой сборки: запускает `programs/nxc-launcher --net testnet`.
//! Программы лежат отдельными файлами в `programs/`, чтобы обновление меняло только изменённые.
fn main() {
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(std::path::Path::to_path_buf)).unwrap_or_default();
    let launcher = dir.join("programs").join(format!("nxc-launcher{}", std::env::consts::EXE_SUFFIX));
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if !args.iter().any(|a| a == "--net") {
        args.splice(0..0, ["--net".to_string(), "testnet".to_string()]);
    }
    match std::process::Command::new(&launcher).args(&args).status() {
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("не запустить {}: {e}", launcher.display());
            std::process::exit(1);
        }
    }
}
