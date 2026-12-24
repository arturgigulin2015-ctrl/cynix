//! Хранение цепи на диске (J-052). Узел хранит ровно то, что требует SPEC 6, и не больше:
//!
//! - `hashes.dat` — хеши всех блоков основной цепи, 32 байта подряд: хеш высоты `h` лежит по
//!   смещению `h × 32` — без индексов. Заголовки старых блоков обычный узел не хранит (J-052),
//!   заголовки последних 60 суток лежат вместе с блоками;
//! - `versions.dat` — поле `version` каждого блока, 4 байта подряд (0 — лёгкий блок): по нему считаются
//!   голоса (SPEC 12, J-135), окна голосования старше окна хранения блоков;
//! - `bodies/NNNNNN.dat` — блоки по 1000 высот в файле: (высота u64, сложности 2×u128,
//!   вес цепи u128, длина u32, байты блока).
//!   Куски старше окна хранения (`history::kept_blocks`, 60 суток) удаляются целиком;
//! - `state.dat` — снимок состояния раз в 1000 блоков (высота u64 + байты `State::encode`),
//!   пишется через временный файл и переименование — сбой не оставит половину снимка.
//!
//! При запуске: хеши всех блоков из заголовков, состояние из снимка, последние блоки из
//! кусков; блоки после снимка проверяются заново. Испорченный хвост отбрасывается.
//! Старый формат `blocks.dat` (всё подряд) переводится в новый и удаляется.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use nxc_chain::{Block, Chain};
use nxc_consensus::Params;
use nxc_crypto::Hash;
use nxc_state::State;

const REC: usize = 32;
/// Начало записи блока в куске: высота, две сложности, вес, длина.
const BODY_HEAD: usize = 8 + 16 + 16 + 16 + 4;
const SEG: u64 = 1_000;
const SNAPSHOT_EVERY: u64 = 1_000;

pub struct Store {
    dir: PathBuf,
    headers: File,
    versions: File,
    /// Последняя записанная высота и её хеш: по ним видно, где новая цепь разошлась с диском.
    tip: u64,
    tip_hash: Hash,
    snap_height: u64,
    /// Открытый кусок тел: номер и файл (чтобы не открывать файл на каждый блок).
    seg: Option<(u64, File)>,
}

fn seg_path(dir: &Path, h: u64) -> PathBuf {
    dir.join("bodies").join(format!("{:06}.dat", h / SEG))
}

fn hash_at(f: &mut File, h: u64) -> Option<Hash> {
    let mut b = [0; REC];
    f.seek(SeekFrom::Start(h * REC as u64)).ok()?;
    f.read_exact(&mut b).ok()?;
    Some(b)
}

fn open_versions(dir: &Path) -> Result<File, String> {
    OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dir.join("versions.dat")).map_err(|e| e.to_string())
}

/// В папке цепь с другим начальным блоком (сеть начали заново, J-143): убрать её файлы в `old-…`.
/// Иначе новые блоки легли бы поверх старых, и после перезапуска узел не поднялся бы. Ничего не стираем.
fn set_aside_foreign(dir: &Path, hashes: &Path, genesis: &Hash, log: &impl Fn(&str)) -> Result<(), String> {
    let Some(first) = File::open(hashes).ok().and_then(|mut f| hash_at(&mut f, 0)).filter(|h| h != genesis) else { return Ok(()) };
    let name = format!("old-{}", first[..4].iter().map(|b| format!("{b:02x}")).collect::<String>());
    let to = (0..).map(|k| dir.join(if k == 0 { name.clone() } else { format!("{name}-{k}") })).find(|p| !p.exists()).expect("свободное имя");
    std::fs::create_dir(&to).map_err(|e| e.to_string())?;
    // `hashes.dat` — последним: сбой посередине — при следующем запуске перенос продолжится.
    for f in ["bodies", "versions.dat", "state.dat", "hashes.dat"] {
        if dir.join(f).exists() {
            std::fs::rename(dir.join(f), to.join(f)).map_err(|e| format!("не перенести {f}: {e}"))?;
        }
    }
    std::fs::create_dir_all(dir.join("bodies")).map_err(|e| e.to_string())?;
    log(&format!("в папке цепь другой сети — убрана в {}, начинаем заново", to.display()));
    Ok(())
}

type Recent = (Block, [u128; 2], u128);

/// Все куски тел: высота → (блок, сложности, вес); последняя запись высоты побеждает.
fn read_bodies(dir: &Path, p: &Params, from: u64) -> HashMap<u64, Recent> {
    let mut out = HashMap::new();
    let Ok(list) = std::fs::read_dir(dir.join("bodies")) else { return out };
    for e in list.flatten() {
        let Ok(data) = std::fs::read(e.path()) else { continue };
        let mut pos = 0;
        while let Some(head) = data.get(pos..pos + BODY_HEAD) {
            let u = |a: usize| u128::from_le_bytes(head[a..a + 16].try_into().expect("16"));
            let h = u64::from_le_bytes(head[..8].try_into().expect("8"));
            let len = u32::from_le_bytes(head[56..60].try_into().expect("4")) as usize;
            let Some(bytes) = data.get(pos + BODY_HEAD..pos + BODY_HEAD + len) else { break };
            if h >= from
                && let Ok(b) = Block::decode(bytes, p.max_block_bytes as usize, p.max_memo_bytes as usize)
            {
                out.insert(h, (b, [u(8), u(24)], u(40)));
            }
            pos += BODY_HEAD + len;
        }
        // Недописанная запись (сбой посреди записи) — отрезать, иначе новые блоки лягут за мусором.
        if pos < data.len()
            && let Ok(f) = OpenOptions::new().write(true).open(e.path())
        {
            let _ = f.set_len(pos as u64);
        }
    }
    out
}

impl Store {
    /// Открыть папку и поднять цепь. `fresh` — цепь с genesis для пустой папки.
    pub fn open(dir: &str, fresh: Chain, genesis_time: u64, log: impl Fn(&str)) -> Result<(Self, Chain), String> {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(dir.join("bodies")).map_err(|e| format!("не создать {}: {e}", dir.display()))?;
        let old = dir.join("blocks.dat");
        let hpath = dir.join("hashes.dat");
        set_aside_foreign(&dir, &hpath, &fresh.tip(), &log)?;
        if old.exists() && !hpath.exists() {
            return Self::migrate(&dir, &old, fresh, log);
        }
        let mut headers = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&hpath).map_err(|e| e.to_string())?;
        let mut raw = Vec::new();
        headers.read_to_end(&mut raw).map_err(|e| e.to_string())?;
        let mut versions = open_versions(&dir)?;
        let p = fresh.p.clone();
        let genesis = fresh.tip();
        // Хеши основной цепи; связь «родитель — потомок» проверяется, разрыв — конец цепи.
        let mut ids: Vec<Hash> = Vec::new();
        // Связь блоков проверяет `Chain::restore` по самим блокам после снимка.
        for r in raw.as_chunks::<REC>().0 {
            let id: Hash = *r;
            if ids.is_empty() && id != genesis {
                break;
            }
            ids.push(id);
        }
        if ids.is_empty() {
            let mut s = Self { dir, headers, versions, tip: 0, tip_hash: genesis, snap_height: 0, seg: None };
            s.write_record(&fresh, 0)?;
            return Ok((s, fresh));
        }
        let (snap_height, state) = match std::fs::read(dir.join("state.dat")) {
            Ok(b) if b.len() > 8 => {
                let h = u64::from_le_bytes(b[..8].try_into().expect("8"));
                (h, State::decode(&b[8..]).ok_or("state.dat испорчен")?)
            }
            _ => (0, fresh.state.clone()),
        };
        let keep = nxc_consensus::history::kept_blocks(&p);
        let from = snap_height.saturating_sub(keep).max(1);
        let mut bodies = read_bodies(&dir, &p, from);
        // Хвост без тел (сбой посреди записи) — отрезаем.
        let mut tip = snap_height;
        while (tip as usize + 1) < ids.len() && bodies.get(&(tip + 1)).is_some_and(|r| r.0.hash() == ids[tip as usize + 1]) {
            tip += 1;
        }
        if snap_height as usize >= ids.len() {
            return Err("снимок state.dat выше цепи в hashes.dat".into());
        }
        if (tip as usize + 1) < ids.len() {
            log(&format!("отброшен хвост без тел блоков: {} блоков", ids.len() - tip as usize - 1));
        }
        ids.truncate(tip as usize + 1);
        let recent: Vec<_> = (from..=tip).filter_map(|h| bodies.remove(&h).filter(|r| r.0.hash() == ids[h as usize])).collect();
        let mut raw = Vec::new();
        versions.read_to_end(&mut raw).map_err(|e| e.to_string())?;
        let mut votes: Vec<u32> = raw.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
        // Папка до J-135 или сбой: чего нет в файле, берём из самих блоков. Нет и там — считать голоса
        // нечем, а угадывать нельзя: узел разошёлся бы с сетью.
        votes.truncate(ids.len());
        if votes.is_empty() {
            votes.push(fresh.vote_at(0).expect("genesis"));
        }
        for (b, _, _) in &recent {
            let (h, v) = (b.header.height as usize, nxc_chain::chain::vote_field(&b.header));
            if h < votes.len() {
                votes[h] = v;
            } else if h == votes.len() {
                votes.push(v);
            }
        }
        if votes.len() < ids.len() {
            return Err("versions.dat неполный — удалите папку цепи, узел скачает её заново".into());
        }
        let chain = Chain::restore(p, genesis_time, &ids, &votes, recent, snap_height, state)?;
        versions.set_len(0).and_then(|()| versions.rewind()).map_err(|e| e.to_string())?;
        versions.write_all(&votes.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).map_err(|e| e.to_string())?;
        headers.set_len((tip + 1) * REC as u64).map_err(|e| e.to_string())?;
        let s = Self { dir, headers, versions, tip, tip_hash: chain.tip(), snap_height, seg: None };
        Ok((s, chain))
    }

    /// Старый `blocks.dat` (все блоки подряд): проиграть, записать в новом виде, удалить.
    fn migrate(dir: &Path, old: &Path, mut chain: Chain, log: impl Fn(&str)) -> Result<(Self, Chain), String> {
        let data = std::fs::read(old).map_err(|e| e.to_string())?;
        let headers = OpenOptions::new().create(true).truncate(true).read(true).write(true).open(dir.join("hashes.dat")).map_err(|e| e.to_string())?;
        let mut s = Self { dir: dir.to_path_buf(), headers, versions: open_versions(dir)?, tip: 0, tip_hash: chain.tip(), snap_height: 0, seg: None };
        s.write_record(&chain, 0)?;
        let mut pos = 0;
        while let Some(len) = data.get(pos..pos + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize) {
            let Some(bytes) = data.get(pos + 4..pos + 4 + len) else { break };
            let Ok(block) = Block::decode(bytes, chain.p.max_block_bytes as usize, chain.p.max_memo_bytes as usize) else { break };
            if chain.submit(block, u64::MAX / 4).is_err() {
                break;
            }
            s.save(&chain)?;
            pos += 4 + len;
        }
        s.snapshot(&chain)?;
        std::fs::remove_file(old).map_err(|e| e.to_string())?;
        log(&format!("старый blocks.dat ({} КБ) переведён в новый формат", data.len() / 1_000));
        Ok((s, chain))
    }

    fn write_record(&mut self, c: &Chain, h: u64) -> Result<(), String> {
        let (b, d, w) = c.record(h).ok_or_else(|| format!("нет блока {h} в памяти"))?;
        self.headers.seek(SeekFrom::Start(h * REC as u64)).map_err(|e| e.to_string())?;
        self.headers.write_all(&b.hash()).map_err(|e| format!("не записать хеш: {e}"))?;
        self.versions.seek(SeekFrom::Start(h * 4)).map_err(|e| e.to_string())?;
        self.versions.write_all(&c.vote_at(h).expect("блок в цепи").to_le_bytes()).map_err(|e| format!("не записать голос: {e}"))?;
        if h > 0 {
            let bytes = b.encode();
            let rec = [&h.to_le_bytes()[..], &d[0].to_le_bytes(), &d[1].to_le_bytes(), &w.to_le_bytes(), &(bytes.len() as u32).to_le_bytes(), &bytes].concat();
            if self.seg.as_ref().is_none_or(|(n, _)| *n != h / SEG) {
                let f = OpenOptions::new().create(true).append(true).open(seg_path(&self.dir, h)).map_err(|e| e.to_string())?;
                self.seg = Some((h / SEG, f));
            }
            let (_, f) = self.seg.as_mut().expect("кусок открыт");
            f.write_all(&rec).map_err(|e| format!("не записать блок: {e}"))?;
        }
        Ok(())
    }

    /// Дописать изменения цепи после принятого блока или смены ветки.
    pub fn save(&mut self, c: &Chain) -> Result<(), String> {
        let tip = c.height();
        if tip == self.tip && c.tip() == self.tip_hash {
            return Ok(());
        }
        // Где цепь в памяти разошлась с диском (смена ветки — не глубже max_reorg_depth).
        let mut h = self.tip.min(tip);
        if c.main_id(self.tip) != Some(self.tip_hash) {
            while h > 0 && hash_at(&mut self.headers, h) != c.main_id(h) {
                h -= 1;
            }
        }
        for x in h + 1..=tip {
            self.write_record(c, x)?;
        }
        if tip < self.tip {
            self.headers.set_len((tip + 1) * REC as u64).map_err(|e| e.to_string())?;
            self.versions.set_len((tip + 1) * 4).map_err(|e| e.to_string())?;
        }
        (self.tip, self.tip_hash) = (tip, c.tip());
        if tip > self.snap_height + SNAPSHOT_EVERY + c.p.max_reorg_depth {
            self.snapshot(c)?;
        }
        Ok(())
    }

    /// Записать снимок состояния и удалить куски тел, которые больше не нужны.
    pub fn snapshot(&mut self, c: &Chain) -> Result<(), String> {
        let (h, bytes) = c.snapshot();
        let tmp = self.dir.join("state.tmp");
        let mut f = File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(&[&h.to_le_bytes()[..], &bytes].concat()).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        self.headers.sync_all().map_err(|e| e.to_string())?;
        self.versions.sync_all().map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, self.dir.join("state.dat")).map_err(|e| e.to_string())?;
        self.snap_height = h;
        // Нужны тела после снимка и всё окно хранения.
        let need_from = (h + 1).min((c.height() + 1).saturating_sub(c.keep_blocks()));
        if let Ok(list) = std::fs::read_dir(self.dir.join("bodies")) {
            for e in list.flatten() {
                let seg = e.file_name().to_string_lossy().trim_end_matches(".dat").parse::<u64>().ok();
                if seg.is_some_and(|s| (s + 1) * SEG <= need_from) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        Ok(())
    }

    /// Сколько байт занято на диске.
    pub fn bytes(&self) -> u64 {
        let size = |p: PathBuf| std::fs::metadata(p).map_or(0, |m| m.len());
        let bodies: u64 = std::fs::read_dir(self.dir.join("bodies")).map_or(0, |l| l.flatten().map(|e| e.metadata().map_or(0, |m| m.len())).sum());
        size(self.dir.join("hashes.dat")) + size(self.dir.join("versions.dat")) + size(self.dir.join("state.dat")) + bodies
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_consensus::algo::Algo;
    use nxc_consensus::params::REGTEST;

    /// Сеть начали заново: старая цепь отложена, новая переживает перезапуск (J-143).
    #[test]
    fn chain_with_other_genesis_is_set_aside() {
        let dir = std::env::temp_dir().join(format!("nxc-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let d = dir.to_str().unwrap();
        let grow = |time: u64, n: u64| {
            let (mut s, mut c) = Store::open(d, Chain::new(REGTEST.clone(), time), time, |_| {}).unwrap();
            for _ in 0..n {
                let h = c.height() + 1;
                let b = c.template([1; 32], c.tip_header().timestamp + 120, Algo::assigned(h));
                c.submit(b, u64::MAX / 4).unwrap();
                s.save(&c).unwrap();
            }
            c.height()
        };
        assert_eq!(grow(1_000, 5), 5);
        assert_eq!(grow(9_000, 2), 2, "новый начальный блок — цепь с нуля");
        assert_eq!(grow(9_000, 1), 3, "после перезапуска — та же новая цепь");
        assert_eq!(std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("old-")).count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
