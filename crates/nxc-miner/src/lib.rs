//! Общее для майнера и моста к майнерам видеокарт (J-046, J-047).

/// Hex без префикса.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Hex с необязательным `0x` → байты; `None` — не hex или не та длина.
pub fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let s = s.strip_prefix("0x").unwrap_or(s);
    if s.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// `nBits` (compact) для 256-битной цели, старший байт первый — как `GetCompact` в Bitcoin/Ravencoin.
pub fn compact(target: &[u8; 32]) -> u32 {
    let Some(first) = target.iter().position(|&b| b != 0) else { return 0 };
    let mut size = (32 - first) as u32;
    let byte = |i: usize| u32::from(*target.get(i).unwrap_or(&0));
    let mut mantissa = (byte(first) << 16) | (byte(first + 1) << 8) | byte(first + 2);
    if mantissa & 0x0080_0000 != 0 {
        mantissa >>= 8;
        size += 1;
    }
    (size << 24) | mantissa
}

/// Сеть ещё не запущена — текст для человека; `None` — майнить можно. До даты запуска узлы не
/// примут ни одного блока (`Params::genesis_time`), и работа пропала бы зря.
pub fn not_launched(p: &nxc_consensus::Params) -> Option<String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if p.launched(now) {
        return None;
    }
    Some(match p.launch_time() {
        Some(t) => format!("сеть ещё не запущена: до запуска {} мин", (t - now).div_ceil(60)),
        None => "сеть ещё не запущена: дата запуска не назначена".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_like_bitcoin() {
        // Цель Bitcoin genesis: 0x00000000ffff0000… ↔ 0x1d00ffff.
        let mut t = [0u8; 32];
        t[4] = 0xff;
        t[5] = 0xff;
        assert_eq!(compact(&t), 0x1d00_ffff);
        let mut hi = [0u8; 32];
        hi[1] = 0x80; // старший бит мантиссы — сдвиг
        assert_eq!(compact(&hi), 0x2000_8000);
        assert_eq!(unhex::<2>("0xa1b2"), Some([0xa1, 0xb2]));
        assert_eq!(unhex::<2>("a1b"), None);
        assert_eq!(hex(&[1, 0xab]), "01ab");
    }
}
