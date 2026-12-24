//! Список счетов с несколькими подписями на этом устройстве (SPEC 2.5, J-133).
//! Файл `multi.txt` рядом со списком кошельков, строка на счёт:
//! `имя<TAB>сколько подписей<TAB>адрес,адрес,…`. Секретов здесь нет: счёт восстанавливается из
//! тех же адресов участников, поэтому потерять файл не страшно.

use std::path::Path;

use nxc_chain::Multi;
use nxc_crypto::PublicKey;
use nxc_crypto::wallet_keys::{address, parse_address};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vault {
    pub name: String,
    pub multi: Multi,
}

/// Состав из строки «адрес,адрес,…».
pub fn parse_members(need: u8, list: &str) -> Option<Multi> {
    Multi::new(need, list.split(',').map(parse_address).collect::<Option<Vec<_>>>()?)
}

/// Счета, где участвует `me`.
pub fn load(file: &Path, me: &PublicKey) -> Vec<Vault> {
    all(file).into_iter().filter(|v| v.multi.keys.contains(me)).collect()
}

fn all(file: &Path) -> Vec<Vault> {
    let text = crate::sys::read_text(file);
    text.lines()
        .filter_map(|l| {
            let mut f = l.splitn(3, '\t');
            let (name, need, keys) = (f.next()?, f.next()?.parse().ok()?, f.next()?);
            Some(Vault { name: name.into(), multi: parse_members(need, keys)? })
        })
        .collect()
}

fn save(file: &Path, list: &[Vault]) -> std::io::Result<()> {
    let line = |v: &Vault| format!("{}\t{}\t{}\n", v.name, v.multi.need, v.multi.keys.iter().map(|k| address(k).to_uppercase()).collect::<Vec<_>>().join(","));
    crate::sys::write(file, list.iter().map(line).collect::<String>().as_bytes())
}

/// Добавить счёт; такой состав уже есть — меняется только имя.
pub fn add(file: &Path, name: &str, multi: Multi) -> std::io::Result<()> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut list = all(file);
    match list.iter_mut().find(|v| v.multi.address() == multi.address()) {
        Some(v) => v.name = name,
        None => list.push(Vault { name, multi }),
    }
    save(file, &list)
}

/// Убрать из списка. Деньги остаются на счёте.
pub fn remove(file: &Path, account: &PublicKey) -> std::io::Result<()> {
    let mut list = all(file);
    list.retain(|v| v.multi.address() != *account);
    save(file, &list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_crypto::Keypair;

    #[test]
    fn same_members_same_account_and_list_survives() {
        let keys: Vec<_> = (1..=3).map(|i| Keypair::from_secret(&[i; 32]).public()).collect();
        let text = |k: &[PublicKey]| k.iter().map(|k| address(k).to_uppercase()).collect::<Vec<_>>().join(",");
        let (a, b) = (parse_members(2, &text(&keys)).unwrap(), parse_members(2, &text(&[keys[2], keys[0], keys[1]])).unwrap());
        assert_eq!(a, b, "второй участник вписал адреса в другом порядке — счёт тот же");
        assert!(parse_members(2, "мусор").is_none() && parse_members(4, &text(&keys)).is_none());

        let f = std::env::temp_dir().join(format!("nxc-multi-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&f);
        add(&f, "Фонд\t проекта", a.clone()).unwrap();
        add(&f, "Фонд", b).unwrap();
        assert_eq!(load(&f, &keys[1]), vec![Vault { name: "Фонд".into(), multi: a.clone() }]);
        assert!(load(&f, &[9; 32]).is_empty(), "чужой кошелёк счёт не видит");
        remove(&f, &a.address()).unwrap();
        assert!(load(&f, &keys[1]).is_empty());
        let _ = std::fs::remove_file(&f);
    }
}
