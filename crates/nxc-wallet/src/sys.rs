//! Время, паузы, файлы и связь с узлом (J-140). В программе — обычные средства системы; в браузере
//! их нет, поэтому страница один раз даёт свои (`set_host`). Остальной кошелёк разницы не знает.

use std::io::{self, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// Что даёт кошельку страница.
pub trait Host: Send + Sync {
    /// Часы, миллисекунды с 1970 года.
    fn now_ms(&self) -> u64;
    fn sleep_ms(&self, ms: u64);
    fn read(&self, path: &str) -> Option<Vec<u8>>;
    fn write(&self, path: &str, data: &[u8]) -> Result<(), String>;
    fn remove(&self, path: &str);
    /// Отдать кадры узлу через шлюз и получить кадры ответа.
    fn rpc(&self, frames: &[u8]) -> Result<Vec<u8>, String>;
}

static HOST: OnceLock<Box<dyn Host>> = OnceLock::new();

/// Второй вызов ничего не меняет.
pub fn set_host(h: Box<dyn Host>) {
    let _ = HOST.set(h);
}

fn host() -> Option<&'static dyn Host> {
    HOST.get().map(Box::as_ref)
}

/// Кошелёк работает на странице: нет потоков, соседних устройств и папок.
pub fn is_web() -> bool {
    host().is_some()
}

pub fn now_secs() -> u64 {
    match host() {
        Some(h) => h.now_ms() / 1_000,
        None => std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
    }
}

/// Секундомер, миллисекунды: годится только для разницы.
pub fn ticks_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    match host() {
        Some(h) => h.now_ms(),
        None => START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64,
    }
}

pub fn sleep(d: Duration) {
    match host() {
        Some(h) => h.sleep_ms(d.as_millis() as u64),
        None => std::thread::sleep(d),
    }
}

pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    match host() {
        Some(h) => h.read(&path.to_string_lossy()).ok_or_else(|| io::ErrorKind::NotFound.into()),
        None => std::fs::read(path),
    }
}

pub fn read_text(path: &Path) -> String {
    read(path).ok().and_then(|b| String::from_utf8(b).ok()).unwrap_or_default()
}

pub fn exists(path: &Path) -> bool {
    match host() {
        Some(h) => h.read(&path.to_string_lossy()).is_some(),
        None => path.exists(),
    }
}

/// Заменить файл целиком: через соседний временный, чтобы сбой не оставил половину.
pub fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(h) = host() {
        return h.write(&path.to_string_lossy(), data).map_err(io::Error::other);
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, path)
}

/// Убрать файл кошелька. На диске он только переименовывается: тем же файлом может пользоваться кошелёк
/// другой сети, и ошибку можно исправить (J-156).
pub fn discard(path: &Path) -> io::Result<()> {
    if let Some(h) = host() {
        h.remove(&path.to_string_lossy());
        return Ok(());
    }
    let mut to = path.as_os_str().to_owned();
    to.push(format!(".deleted-{}", now_secs()));
    std::fs::rename(path, to)
}

/// Новый файл только для хозяина; существующий не трогает.
pub fn create_new(path: &Path, data: &[u8]) -> io::Result<()> {
    if is_web() {
        return if exists(path) { Err(io::ErrorKind::AlreadyExists.into()) } else { write(path, data) };
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)?.write_all(data)
}

pub fn full_path(path: &str) -> PathBuf {
    if is_web() { path.into() } else { std::fs::canonicalize(path).unwrap_or_else(|_| path.into()) }
}

/// Соединение с узлом: прямое или через шлюз сайта.
pub(crate) enum Link {
    Tcp(BufReader<TcpStream>),
    Web { out: Vec<u8>, got: io::Cursor<Vec<u8>> },
}

impl Link {
    pub(crate) fn web() -> Self {
        Self::Web { out: Vec::new(), got: io::Cursor::default() }
    }
}

impl Read for Link {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(s) => s.read(buf),
            Self::Web { got, .. } => got.read(buf),
        }
    }
}

impl Write for Link {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(s) => s.get_mut().write(buf),
            Self::Web { out, .. } => out.write(buf),
        }
    }

    /// Каждое сообщение заканчивается `flush`: здесь запрос уходит шлюзу целиком.
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(s) => s.get_mut().flush(),
            Self::Web { out, got } => {
                let h = host().ok_or(io::ErrorKind::NotConnected)?;
                *got = io::Cursor::new(h.rpc(&std::mem::take(out)).map_err(io::Error::other)?);
                Ok(())
            }
        }
    }
}
