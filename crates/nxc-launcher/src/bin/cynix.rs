//! Файл запуска из готовой сборки: запускает `programs/nxc-launcher` (в папке разработчика — рядом).
//! Вопрос «терминал или окно» задаёт сам лаунчер при каждом запуске (J-082).
//! Программы лежат отдельными файлами в `programs/`, чтобы обновление меняло только изменённые.
fn main() {
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(std::path::Path::to_path_buf)).unwrap_or_default();
    let file = format!("nxc-launcher{}", std::env::consts::EXE_SUFFIX);
    let packed = dir.join("programs").join(&file);
    let launcher = if packed.exists() { packed } else { dir.join(file) };
    match std::process::Command::new(&launcher).args(std::env::args().skip(1)).status() {
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("cannot start {}: {e}", launcher.display());
            std::process::exit(1);
        }
    }
}
