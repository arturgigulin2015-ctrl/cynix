//! Значок программы (J-129): окно само добавляет себя в меню приложений и меняет значок вместе с темой.
//!
//! Linux: ярлык `cynix-app.desktop` в папке ярлыков человека (`~/.local/share/applications`) и две
//! картинки в `~/.local/share/cynix/icons`. На Wayland значок в панели берётся только из ярлыка,
//! поэтому смена темы переписывает в нём строку `Icon`. Имя ярлыка — имя программы: по нему рабочий
//! стол узнаёт, чьё это окно. Права администратора не нужны, удалить — стереть ярлык и папку.

use std::io;
use std::path::{Path, PathBuf};

const NAME: &str = "cynix-app.desktop";
const DARK: &[u8] = include_bytes!("../../../assets/icons/cynix-dark.png");
const LIGHT: &[u8] = include_bytes!("../../../assets/icons/cynix-light.png");

/// Папка данных человека: `XDG_DATA_HOME` или `~/.local/share`.
fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share")))
}

/// Записать, только если содержимое другое: рабочий стол перечитывает ярлыки при каждом изменении.
/// Через временный файл — чтобы он не прочитал ярлык наполовину.
fn put(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if std::fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Путь для строки `Exec`: в кавычках, со знаками, которые ярлык понимает по-своему.
fn exec_path(p: &str) -> String {
    let mut out = String::from("\"");
    for c in p.chars() {
        match c {
            // Обратная черта разбирается дважды: как строка файла и как кавычки команды.
            '\\' => out.push_str("\\\\\\\\"),
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn entry(exe: &str, icon: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Cynix\nComment=Cynix wallet, miner and node\nComment[ru]=Кошелёк, майнер и узел Cynix\nExec={}\nTryExec={}\nIcon={}\nTerminal=false\nCategories=Office;Finance;\nStartupWMClass=cynix-app\n",
        exec_path(exe),
        exe.replace('\\', "\\\\"),
        icon.replace('\\', "\\\\"),
    )
}

/// Добавить программу в меню приложений или обновить ярлык. `light` — значок светлой темы;
/// `None` — оставить как было (новый ярлык — тёмный). Путь к программе обновляется при каждом
/// запуске: папку могли перенести. Папку удалили — `TryExec` прячет ярлык сам.
pub fn install(light: Option<bool>) -> io::Result<()> {
    let home = data_home().ok_or_else(|| io::Error::other("нет папки данных"))?;
    install_to(&home, &std::env::current_exe()?, light)
}

fn install_to(home: &Path, exe: &Path, light: Option<bool>) -> io::Result<()> {
    let (apps, icons) = (home.join("applications"), home.join("cynix/icons"));
    std::fs::create_dir_all(&apps)?;
    std::fs::create_dir_all(&icons)?;
    let (dark_png, light_png) = (icons.join("cynix-dark.png"), icons.join("cynix-light.png"));
    put(&dark_png, DARK)?;
    put(&light_png, LIGHT)?;
    let file = apps.join(NAME);
    let light = light.unwrap_or_else(|| std::fs::read_to_string(&file).is_ok_and(|s| s.contains("cynix-light.png\n")));
    let icon = if light { light_png } else { dark_png };
    put(&file, entry(&exe.to_string_lossy(), &icon.to_string_lossy()).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_follows_theme_and_program_path() {
        let home = std::env::temp_dir().join(format!("cynix-desktop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let read = || std::fs::read_to_string(home.join("applications").join(NAME)).expect("ярлык");
        install_to(&home, Path::new("/opt/My Games/cynix-app"), None).expect("первый запуск");
        assert!(read().contains("Exec=\"/opt/My Games/cynix-app\"\n") && read().contains("cynix-dark.png\n"));
        install_to(&home, Path::new("/opt/a/cynix-app"), Some(true)).expect("светлая тема");
        assert!(read().contains("cynix-light.png\n"));
        // Следующий запуск из другой папки: путь новый, значок остаётся светлым.
        install_to(&home, Path::new("/opt/b/cynix-app"), None).expect("перенесли папку");
        assert!(read().contains("Exec=\"/opt/b/cynix-app\"\n") && read().contains("cynix-light.png\n"));
        install_to(&home, Path::new("/opt/b/cynix-app"), Some(false)).expect("тёмная тема");
        assert!(read().contains("cynix-dark.png\n") && home.join("cynix/icons/cynix-light.png").exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn special_signs_in_path_are_escaped() {
        assert_eq!(exec_path("/a b/100%/$x"), "\"/a b/100%%/\\\\$x\"");
    }
}
