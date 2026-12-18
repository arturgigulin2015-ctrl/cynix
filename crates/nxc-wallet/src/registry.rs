//! Список кошельков устройства (J-079): имя, файл, адрес, синхронизация вкл/выкл.
//! Файл `wallets.txt`, строка на кошелёк: `имя<TAB>адрес<TAB>синхронизация 1/0<TAB>путь`.
//! Здесь же имя и номер этого устройства (`device.txt`) — по ним устройства узнают друг друга.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Пусто — имени нет (показывается «Кошелёк N»; при синхронизации берётся имя с другого устройства).
    pub name: String,
    pub address: String,
    pub sync: bool,
    pub path: PathBuf,
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c == '\t' || c == '\n' || c == '\r' { ' ' } else { c }).collect::<String>().trim().to_string()
}

pub fn load(list: &Path) -> Vec<Entry> {
    std::fs::read_to_string(list)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, '\t');
            Some(Entry { name: f.next()?.into(), address: f.next()?.into(), sync: f.next()? == "1", path: f.next()?.into() })
        })
        .collect()
}

pub fn save(list: &Path, entries: &[Entry]) -> std::io::Result<()> {
    let body: String = entries.iter().map(|e| format!("{}\t{}\t{}\t{}\n", clean(&e.name), e.address, if e.sync { 1 } else { 0 }, e.path.display())).collect();
    if let Some(d) = list.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = list.with_extension("tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(tmp, list)
}

/// Добавить кошелёк или обновить путь, если такой адрес уже есть. Возвращает номер (с 0).
pub fn add(list: &Path, name: &str, address: &str, path: &Path) -> std::io::Result<usize> {
    let mut e = load(list);
    let i = match e.iter().position(|x| x.address == address) {
        Some(i) => {
            e[i].path = path.to_path_buf();
            i
        }
        None => {
            e.push(Entry { name: clean(name), address: address.into(), sync: true, path: path.to_path_buf() });
            e.len() - 1
        }
    };
    save(list, &e)?;
    Ok(i)
}

/// Номер и имя этого устройства. Номер создаётся один раз случайно.
pub fn device(list: &Path) -> (String, String) {
    let file = list.with_file_name("device.txt");
    if let Some((id, name)) = std::fs::read_to_string(&file).ok().and_then(|s| s.trim().split_once('\t').map(|(a, b)| (a.to_string(), b.to_string()))) {
        return (id, name);
    }
    let mut r = [0u8; 8];
    getrandom::fill(&mut r).expect("случайность ОС");
    let id: String = r.iter().map(|b| format!("{b:02x}")).collect();
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| clean(&s))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "устройство".into());
    let _ = std::fs::write(&file, format!("{id}\t{name}\n"));
    (id, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_rename_by_address_and_roundtrip() {
        let dir = std::env::temp_dir().join(format!("nxc-reg-{}", std::process::id()));
        let list = dir.join("wallets.txt");
        let _ = std::fs::remove_file(&list);
        assert_eq!(add(&list, "Основной\t", "M1A", Path::new("/a.nxcw")).unwrap(), 0);
        assert_eq!(add(&list, "", "M1B", Path::new("/b c.nxcw")).unwrap(), 1);
        assert_eq!(add(&list, "другое", "M1A", Path::new("/new.nxcw")).unwrap(), 0);
        let e = load(&list);
        assert_eq!(e.len(), 2);
        assert_eq!((e[0].name.as_str(), e[0].path.as_path()), ("Основной", Path::new("/new.nxcw")));
        assert_eq!((e[1].name.as_str(), e[1].path.as_path()), ("", Path::new("/b c.nxcw")));
        let (id, _) = device(&list);
        assert_eq!(device(&list).0, id);
        let _ = std::fs::remove_dir_all(dir);
    }
}
