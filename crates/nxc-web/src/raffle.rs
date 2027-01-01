//! Розыгрыш к запуску (SPEC 3.9, J-158). Участники — замки в самой цепи, шлюз их только читает.
//! Сид создаётся один раз и лежит в `<файл>.seed`; до розыгрыша наружу идёт только его хеш.
//! В час розыгрыша список замирает и пишется в `<файл>`: «адрес основной сети, записано, место, приз».

use std::io::{Read, Write};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use nxc_consensus::COIN;
use nxc_consensus::params::{RAFFLE_MAX, RAFFLE_MIN, RAFFLE_PRIZES};
use nxc_crypto::sha256;
use nxc_crypto::wallet_keys::{address, parse_address};
use nxc_p2p::app::Reply;
use nxc_wallet::raffle::{draw, key, sectors};

type Key = [u8; 32];

/// Сектора и, после розыгрыша, победители по местам.
type Wheel = (Vec<(Key, u64)>, Option<Vec<usize>>);

pub struct Raffle {
    file: String,
    seed: Key,
    until: u64,
    /// Кошелёк автора: его записи не участвуют (J-160).
    skip: Option<Key>,
    now: Mutex<Wheel>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Сначала целиком рядом, потом переименовать: обрыв питания не оставит половину файла.
fn save(file: &str, text: &str) -> std::io::Result<()> {
    let tmp = format!("{file}.new");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(tmp, file)
}

impl Raffle {
    pub fn open(file: String, until: u64, skip: Option<Key>) -> Result<Self, String> {
        let seed_file = format!("{file}.seed");
        let err = |e: std::io::Error| format!("{seed_file}: {e}");
        let seed: Key = match std::fs::read_to_string(&seed_file) {
            Ok(t) => {
                let t = t.trim();
                let ok = t.len() == 64 && t.is_ascii();
                ok.then(|| (0..32).map(|i| u8::from_str_radix(&t[2 * i..2 * i + 2], 16)).collect::<Result<Vec<_>, _>>().ok()?.try_into().ok()).flatten().ok_or(format!("{seed_file}: сид испорчен"))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut s = [0; 32];
                std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut s)).map_err(err)?;
                save(&seed_file, &hex(&s)).map_err(err)?;
                s
            }
            Err(e) => return Err(err(e)),
        };
        let mut now = (Vec::new(), None);
        match std::fs::read_to_string(&file) {
            Ok(t) => {
                for l in t.lines() {
                    let w: Vec<_> = l.split_whitespace().collect();
                    let row = w.first().and_then(|a| parse_address(a)).zip(w.get(1).and_then(|a| a.parse().ok()));
                    now.0.push(row.ok_or(format!("{file}: непонятная строка {l}"))?);
                }
                now.1 = Some(draw(&seed, &now.0));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{file}: {e}")),
        }
        Ok(Self { file, seed, until, skip, now: Mutex::new(now) })
    }

    /// Раз в несколько секунд: свежий список, а когда пришёл час — розыгрыш, один раз и навсегда.
    pub fn update(&self, locks: impl Fn(&Key) -> std::io::Result<nxc_wallet::ChainLocks>) {
        self.update_at(secs(), locks);
    }

    fn update_at(&self, t: u64, locks: impl Fn(&Key) -> std::io::Result<nxc_wallet::ChainLocks>) {
        if self.now.lock().expect("розыгрыш").1.is_some() {
            return;
        }
        let list = match locks(&key()) {
            Ok((_, l)) => sectors(l.iter().map(|(_, l)| l).filter(|l| Some(l.owner) != self.skip)),
            Err(e) => return eprintln!("розыгрыш: узел не ответил: {e}"),
        };
        let mut won = None;
        if t >= self.until {
            let w = draw(&self.seed, &list);
            let place = |i: usize| w.iter().position(|x| *x == i);
            let text: String = list.iter().enumerate().map(|(i, (k, a))| format!("{} {a} {} {}\n", address(k).to_uppercase(), place(i).map_or(0, |p| p + 1), place(i).map_or(0, |p| RAFFLE_PRIZES[p]))).collect();
            if let Err(e) = save(&self.file, &text) {
                return eprintln!("розыгрыш не записан: {e}");
            }
            println!("розыгрыш проведён, участников {}", list.len());
            won = Some(w);
        }
        *self.now.lock().expect("розыгрыш") = (list, won);
    }

    pub fn status(&self) -> Reply {
        let n = self.now.lock().expect("розыгрыш");
        let list = |v: Vec<String>| format!("[{}]", v.join(","));
        let r = Reply::ok()
            .bool("open", n.1.is_none() && secs() < self.until)
            .bool("done", n.1.is_some())
            .num("until", self.until)
            .num("places", RAFFLE_MAX as u64)
            .num("min", RAFFLE_MIN / COIN)
            .str("seed_hash", &hex(&sha256(&self.seed)))
            .raw("prizes", list(RAFFLE_PRIZES.iter().map(|p| (p / COIN).to_string()).collect()))
            .raw("list", list(n.0.iter().map(|(k, a)| Reply::ok().str("main", &address(k).to_uppercase()).num("amount", *a).object()).collect()));
        match &n.1 {
            Some(w) => r.str("seed", &hex(&self.seed)).raw("won", list(w.iter().map(usize::to_string).collect())),
            None => r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_consensus::params::RAFFLE_UNLOCK;

    /// До срока сид не виден; после — список замирает, и перезапуск ничего не меняет.
    #[test]
    fn seed_is_hidden_until_the_draw_and_result_survives_restart() {
        let file = std::env::temp_dir().join(format!("nxc-raffle-{}", std::process::id())).to_string_lossy().into_owned();
        let clean = || ["", ".seed"].map(|x| std::fs::remove_file(format!("{file}{x}")));
        let _ = clean();
        let lock = |i: u8, n: u64| ([i; 32], nxc_state::Lock { owner: [i; 32], to: key(), amount: n * COIN, hash: nxc_crypto::Keypair::from_secret(&[i; 32]).public(), until: RAFFLE_UNLOCK });
        let r = Raffle::open(file.clone(), 100, None).unwrap();
        let seed = hex(&r.seed);
        r.update_at(99, |_| Ok((0, vec![lock(1, 5), lock(2, 6)])));
        let s = r.status().line(None);
        assert!(s.contains(&hex(&sha256(&r.seed))) && !s.contains(&seed) && s.contains("\"done\":false"));
        // Сид переживает перезапуск; ошибка узла в час розыгрыша не даёт пустого результата.
        let r = Raffle::open(file.clone(), 100, None).unwrap();
        assert_eq!(hex(&r.seed), seed);
        r.update_at(100, |_| Err(std::io::ErrorKind::TimedOut.into()));
        assert!(r.status().line(None).contains("\"done\":false"));
        r.update_at(101, |_| Ok((0, (1..=4).map(|i| lock(i, 5)).collect())));
        r.update_at(102, |_| Ok((0, vec![lock(9, 500)])));
        let s = r.status().line(None);
        assert!(s.contains(&format!("\"seed\":\"{seed}\"")) && s.contains("\"done\":true"));
        assert_eq!(Raffle::open(file.clone(), 100, None).unwrap().status().line(None), s);
        let t = std::fs::read_to_string(&file).unwrap();
        assert!(t.lines().count() == 4 && t.contains(" 1 1000000000000\n") && t.contains(" 3 250000000000\n"));
        let _ = clean();
    }

    /// J-160: записи автора не попадают ни в список, ни в победители.
    #[test]
    fn author_is_left_out() {
        let file = std::env::temp_dir().join(format!("nxc-raffle-skip-{}", std::process::id())).to_string_lossy().into_owned();
        let clean = || ["", ".seed"].map(|x| std::fs::remove_file(format!("{file}{x}")));
        let _ = clean();
        let main = |i: u8| nxc_crypto::Keypair::from_secret(&[i; 32]).public();
        let lock = |i: u8, n: u64| ([i; 32], nxc_state::Lock { owner: [i; 32], to: key(), amount: n * COIN, hash: main(i), until: RAFFLE_UNLOCK });
        let r = Raffle::open(file.clone(), 100, Some([1; 32])).unwrap();
        for t in [99, 100] {
            r.update_at(t, |_| Ok((0, vec![lock(1, 1001), lock(2, 520)])));
            assert_eq!(r.now.lock().unwrap().0, vec![(main(2), 520 * COIN)]);
        }
        let t = std::fs::read_to_string(&file).unwrap();
        assert!(t.lines().count() == 1 && t.contains(" 1 1000000000000\n"));
        let _ = clean();
    }
}
