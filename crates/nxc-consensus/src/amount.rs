//! Суммы в атомах. SPEC 1: 1 NXC = 100 000 000 атомов, тип `u64`.

/// Атомов в одной монете.
pub const COIN: u64 = 100_000_000;

/// Формат для людей: разделитель тысяч — пробел, всегда 8 знаков после точки.
/// `5_000_000_000` → `"50.00000000"`, `5_000_000_000_000_000` → `"50 000 000.00000000"`.
pub fn format_atoms(atoms: u64) -> String {
    let whole = atoms / COIN;
    let frac = atoms % COIN;
    let digits = whole.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(' ');
        }
        grouped.push(ch);
    }
    format!("{grouped}.{frac:08}")
}

/// Сумма от человека: `"1.5"`, `"0.00000001"`, `"1 000"` → атомы. Больше 8 знаков после точки,
/// лишние символы или переполнение — `None` (только целые числа, без дробей с плавающей точкой).
pub fn parse_amount(s: &str) -> Option<u64> {
    let s: String = s.chars().filter(|c| *c != ' ' && *c != '_').collect();
    let (whole, frac) = s.split_once('.').unwrap_or((&s, ""));
    if whole.is_empty() && frac.is_empty() || frac.len() > 8 || !(whole.bytes().chain(frac.bytes())).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let w: u64 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let f: u64 = if frac.is_empty() { 0 } else { format!("{frac:0<8}").parse().ok()? };
    w.checked_mul(COIN)?.checked_add(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_human_amounts() {
        assert_eq!(parse_amount("1.5"), Some(150_000_000));
        assert_eq!(parse_amount("0.00000001"), Some(1));
        assert_eq!(parse_amount("1 000"), Some(1_000 * COIN));
        assert_eq!(parse_amount(".5"), Some(50_000_000));
        assert_eq!(parse_amount("1.000000001"), None, "больше 8 знаков");
        assert_eq!(parse_amount("-1"), None);
        assert_eq!(parse_amount("1e5"), None);
        assert_eq!(parse_amount(""), None);
        assert_eq!(parse_amount("999999999999"), None, "переполнение");
    }

    #[test]
    fn formats_with_thousands_and_eight_decimals() {
        assert_eq!(format_atoms(0), "0.00000000");
        assert_eq!(format_atoms(1), "0.00000001");
        assert_eq!(format_atoms(50 * COIN), "50.00000000");
        assert_eq!(format_atoms(1_234 * COIN + 5), "1 234.00000005");
        assert_eq!(format_atoms(50_000_000 * COIN), "50 000 000.00000000");
    }
}
