//! Запись на подарок к запуску (SPEC 3.8, J-153). Только у шлюза тестовой сети с ключом `--gifts файл`.
//! Файл — строки «адрес основной сети, тестовый адрес, время»; из него `scripts/launch_copy.sh`
//! берёт список в сборку. Адреса сети (IP) — только в памяти, на диск не пишутся.

use std::collections::HashMap;
use std::io::Write;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use nxc_consensus::params::{LAUNCH_GIFT, LAUNCH_GIFT_BLOCKS, LAUNCH_GIFT_MAX, LAUNCH_GIFT_PER_IP, LAUNCH_GIFT_SENDS, LAUNCH_GIFT_UNTIL};
use nxc_crypto::wallet_keys::{address, parse_address};
use nxc_p2p::app::Reply;

type Key = [u8; 32];

struct Entry {
    main: Key,
    test: Key,
}

pub struct Gifts {
    file: String,
    list: Mutex<(Vec<Entry>, HashMap<IpAddr, u64>)>,
}

/// Дом с IPv6 получает целую сеть /64 — считаем её одним адресом.
fn home(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v) => IpAddr::V6((u128::from(v) >> 64 << 64).into()),
        v4 => v4,
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(u64::MAX, |d| d.as_secs())
}

impl Gifts {
    /// Испорченная строка — ошибка запуска: молча потерять участника нельзя.
    pub fn open(file: String) -> Result<Self, String> {
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{file}: {e}")),
        };
        let mut list = Vec::new();
        for l in text.lines() {
            let mut w = l.split_whitespace().map(parse_address);
            let (Some(Some(main)), Some(Some(test))) = (w.next(), w.next()) else { return Err(format!("{file}: непонятная строка {l}")) };
            list.push(Entry { main, test });
        }
        Ok(Self { file, list: Mutex::new((list, HashMap::new())) })
    }

    /// Условия акции и как дела у этого адреса: тестового или уже записанного основного.
    pub fn status(&self, test: Option<Key>, done: impl Fn(&Key) -> (u64, u64)) -> Reply {
        self.status_at(now(), test, done)
    }

    fn status_at(&self, now: u64, test: Option<Key>, done: impl Fn(&Key) -> (u64, u64)) -> Reply {
        let l = self.list.lock().expect("список");
        let r = Reply::ok()
            .bool("open", now < LAUNCH_GIFT_UNTIL && l.0.len() < LAUNCH_GIFT_MAX)
            .num("until", LAUNCH_GIFT_UNTIL)
            .num("amount", LAUNCH_GIFT / nxc_consensus::COIN)
            .num("places", LAUNCH_GIFT_MAX as u64)
            .num("taken", l.0.len() as u64)
            .num("need_blocks", LAUNCH_GIFT_BLOCKS)
            .num("need_sends", LAUNCH_GIFT_SENDS);
        let Some(t) = test else { return r };
        let main = l.0.iter().find(|e| e.test == t || e.main == t).map(|e| address(&e.main).to_uppercase()).unwrap_or_default();
        let (blocks, sends) = done(&t);
        r.num("blocks", blocks).num("sends", sends).str("main", &main)
    }

    pub fn join(&self, claim: &str, ip: IpAddr, done: impl Fn(&Key) -> (u64, u64)) -> Reply {
        self.join_at(now(), claim, ip, done)
    }

    fn join_at(&self, now: u64, claim: &str, ip: IpAddr, done: impl Fn(&Key) -> (u64, u64)) -> Reply {
        let Some((test, main)) = nxc_wallet::gift::check(claim) else { return Reply::err("bad_claim", "заявка с ошибкой") };
        let mut l = self.list.lock().expect("список");
        let (list, ips) = &mut *l;
        // Повтор той же заявки — не ошибка: ответ мог потеряться по дороге.
        if list.iter().any(|e| e.test == test && e.main == main) {
            return Reply::ok().bool("again", true);
        }
        if now >= LAUNCH_GIFT_UNTIL {
            return Reply::err("gift_closed", "запись закончилась");
        }
        if list.iter().any(|e| e.test == test || e.main == main) {
            return Reply::err("gift_used", "этот кошелёк уже записан");
        }
        if list.len() >= LAUNCH_GIFT_MAX {
            return Reply::err("gift_full", "мест больше нет");
        }
        let (blocks, sends) = done(&test);
        if blocks < LAUNCH_GIFT_BLOCKS || sends < LAUNCH_GIFT_SENDS {
            return Reply::err("gift_early", "условия ещё не выполнены");
        }
        let n = ips.entry(home(ip)).or_default();
        if *n >= LAUNCH_GIFT_PER_IP {
            return Reply::err("gift_many", "с этого подключения уже записались");
        }
        let line = format!("{} {} {now}\n", address(&main).to_uppercase(), address(&test).to_uppercase());
        let saved = std::fs::OpenOptions::new().create(true).append(true).open(&self.file).and_then(|mut f| f.write_all(line.as_bytes()).and_then(|()| f.sync_all()));
        if let Err(e) = saved {
            eprintln!("заявка не записана: {e}");
            return Reply::err("io", "не удалось записать, попробуйте позже");
        }
        *n += 1;
        list.push(Entry { main, test });
        Reply::ok().bool("again", false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_crypto::Keypair;

    fn claim(i: u8, main: u8) -> String {
        nxc_wallet::gift::claim(&Keypair::from_secret(&[i; 32]), &Keypair::from_secret(&[main; 32]).public())
    }

    #[test]
    fn signup_rules_and_restart() {
        let dir = std::env::temp_dir().join(format!("nxc-gifts-{}", std::process::id()));
        let file = dir.to_string_lossy().into_owned();
        let _ = std::fs::remove_file(&file);
        let g = Gifts::open(file.clone()).unwrap();
        let ip = |n: u8| IpAddr::from([10, 0, 0, n]);
        let (t, two, one) = (LAUNCH_GIFT_UNTIL - 1, |_: &Key| (LAUNCH_GIFT_BLOCKS, LAUNCH_GIFT_SENDS), |_: &Key| (LAUNCH_GIFT_BLOCKS, LAUNCH_GIFT_SENDS - 1));
        let has = |r: Reply, s: &str| {
            let l = r.line(None);
            assert!(l.contains(s), "{l} без {s}");
        };
        has(g.join_at(t, "zz", ip(1), two), "bad_claim");
        has(g.join_at(t, &claim(1, 101), ip(1), one), "gift_early");
        has(g.join_at(t, &claim(1, 101), ip(1), |_: &Key| (0, 99)), "gift_early");
        has(g.join_at(t + 1, &claim(1, 101), ip(1), two), "gift_closed");
        has(g.join_at(t, &claim(1, 101), ip(1), two), "\"again\":false");
        has(g.join_at(t + 1, &claim(1, 101), ip(1), two), "\"again\":true");
        has(g.join_at(t, &claim(1, 102), ip(1), two), "gift_used");
        has(g.join_at(t, &claim(2, 101), ip(1), two), "gift_used");
        for i in 2..=LAUNCH_GIFT_PER_IP as u8 {
            has(g.join_at(t, &claim(i, 100 + i), ip(1), two), "\"ok\":true");
        }
        has(g.join_at(t, &claim(50, 150), ip(1), two), "gift_many");
        has(g.join_at(t, &claim(50, 150), ip(2), two), "\"ok\":true");
        // После перезапуска список тот же.
        let g = Gifts::open(file.clone()).unwrap();
        let taken = LAUNCH_GIFT_PER_IP + 1;
        let me = Keypair::from_secret(&[1; 32]).public();
        has(g.status_at(t, Some(me), one), &format!("\"taken\":{taken}"));
        has(g.status_at(t, Some(me), one), "\"main\":\"M1");
        has(g.status_at(t, Some(Keypair::from_secret(&[101; 32]).public()), one), "\"main\":\"M1");
        for i in taken..LAUNCH_GIFT_MAX as u64 {
            let i = 100 + i as u8;
            has(g.join_at(t, &nxc_wallet::gift::claim(&Keypair::from_secret(&[i; 32]), &Keypair::from_secret(&[[i; 16], [1; 16]].concat().try_into().unwrap()).public()), ip(i), two), "\"ok\":true");
        }
        has(g.join_at(t, &claim(60, 160), ip(200), two), "gift_full");
        has(g.status_at(t, None, two), "\"open\":false");
        std::fs::write(&file, "мусор\n").unwrap();
        assert!(Gifts::open(file.clone()).is_err());
        std::fs::remove_file(&file).unwrap();
    }
}
