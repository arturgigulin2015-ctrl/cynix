//! Значок программы (J-129): окно само добавляет себя в меню приложений и меняет значок вместе с темой.
//!
//! Linux: ярлык `cynix-app.desktop` в папке ярлыков человека (`~/.local/share/applications`) и
//! картинка `cynix-app.png` в его папке значков (`~/.local/share/icons/hicolor`). На Wayland значок
//! окна берётся только из ярлыка. Имя ярлыка — имя программы: по нему рабочий стол узнаёт окно.
//!
//! Смена темы (J-130): имя значка постоянное, меняется сама картинка. Меню приложений GNOME держит
//! уже созданный значок и новый путь из ярлыка не замечает до выхода из системы, зато значки по
//! имени обновляет, когда изменилась папка значков, — её время мы и отмечаем. Замечает он это при
//! следующем поиске значка, а его вызывает перечитывание ярлыка, поэтому ярлык тоже меняется
//! (строка `X-Cynix-Theme`). Права администратора не нужны; удалить — стереть ярлык и картинку.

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

/// Записать, только если содержимое другое (`true` — записали): рабочий стол перечитывает ярлыки при каждом изменении.
/// Через временный файл — чтобы он не прочитал ярлык наполовину.
fn put(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    if std::fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(false);
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(true)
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

fn entry(exe: &str, light: bool) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Cynix\nComment=Cynix wallet, miner and node\nComment[ru]=Кошелёк, майнер и узел Cynix\nExec={}\nTryExec={}\nIcon=cynix-app\nTerminal=false\nCategories=Office;Finance;\nStartupWMClass=cynix-app\nX-Cynix-Theme={}\n",
        exec_path(exe),
        exe.replace('\\', "\\\\"),
        if light { "light" } else { "dark" },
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
    let (apps, icons, theme) = (home.join("applications"), home.join("icons"), home.join("icons/hicolor"));
    let pictures = theme.join("512x512/apps");
    std::fs::create_dir_all(&apps)?;
    std::fs::create_dir_all(&pictures)?;
    let file = apps.join(NAME);
    // `cynix-light.png` — ярлык версии 0.4.1.
    let light = light.unwrap_or_else(|| std::fs::read_to_string(&file).is_ok_and(|s| s.contains("X-Cynix-Theme=light\n") || s.contains("cynix-light.png\n")));
    if put(&pictures.join("cynix-app.png"), if light { LIGHT } else { DARK })? {
        // Рабочий стол следит за временем папок, а не картинок. `hicolor` — ещё и чтобы он не верил
        // списку значков `icon-theme.cache`, где нашего нет.
        let now = std::time::SystemTime::now();
        for dir in [&theme, &icons] {
            std::fs::File::open(dir)?.set_modified(now)?;
        }
    }
    put(&file, entry(&exe.to_string_lossy(), light).as_bytes())?;
    // Картинки версии 0.4.1 больше не нужны; папки стираются, только если пусты.
    let old = home.join("cynix/icons");
    for f in ["cynix-dark.png", "cynix-light.png"] {
        let _ = std::fs::remove_file(old.join(f));
    }
    let _ = std::fs::remove_dir(&old).and_then(|()| std::fs::remove_dir(home.join("cynix")));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_follows_theme_and_program_path() {
        let home = std::env::temp_dir().join(format!("cynix-desktop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let read = || std::fs::read_to_string(home.join("applications").join(NAME)).expect("ярлык");
        let picture = || std::fs::read(home.join("icons/hicolor/512x512/apps/cynix-app.png")).expect("картинка");
        let touched = || std::fs::metadata(home.join("icons")).and_then(|m| m.modified()).expect("папка значков");
        install_to(&home, Path::new("/opt/My Games/cynix-app"), None).expect("первый запуск");
        assert!(read().contains("Exec=\"/opt/My Games/cynix-app\"\n") && read().contains("Icon=cynix-app\n") && picture() == DARK);
        // Регрессия J-130: смена темы меняет картинку, ярлык и время папки значков.
        let before = (read(), touched());
        std::thread::sleep(std::time::Duration::from_millis(20));
        install_to(&home, Path::new("/opt/My Games/cynix-app"), Some(true)).expect("светлая тема");
        assert!(picture() == LIGHT && read() != before.0 && touched() > before.1);
        // Следующий запуск из другой папки: путь новый, значок остаётся светлым.
        install_to(&home, Path::new("/opt/b/cynix-app"), None).expect("перенесли папку");
        assert!(read().contains("Exec=\"/opt/b/cynix-app\"\n") && picture() == LIGHT);
        install_to(&home, Path::new("/opt/b/cynix-app"), Some(false)).expect("тёмная тема");
        assert!(picture() == DARK);
        // Ярлык версии 0.4.1 со светлым значком: тема сохраняется, старые картинки убраны.
        std::fs::create_dir_all(home.join("cynix/icons")).expect("папка");
        std::fs::write(home.join("cynix/icons/cynix-light.png"), LIGHT).expect("картинка");
        std::fs::write(home.join("applications").join(NAME), "Icon=/x/cynix/icons/cynix-light.png\n").expect("ярлык");
        install_to(&home, Path::new("/opt/b/cynix-app"), None).expect("обновление");
        assert!(picture() == LIGHT && !home.join("cynix").exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn special_signs_in_path_are_escaped() {
        assert_eq!(exec_path("/a b/100%/$x"), "\"/a b/100%%/\\\\$x\"");
    }
}
