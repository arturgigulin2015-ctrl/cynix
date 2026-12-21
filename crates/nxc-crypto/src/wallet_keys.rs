//! Ключи пользователя (SPEC 1, J-043): слова BIP39 → seed → ключ SLIP-0010 (Ed25519, только
//! hardened) → адрес bech32m (HRP `m`, 32 байта ключа, ровно 60 символов).
//! Всё по открытым стандартам и сверено с их контрольными примерами: те же слова дают те же
//! ключи в любом совместимом кошельке. SHA-2 — библиотека `sha2`; HMAC и PBKDF2 — короткие
//! обёртки по RFC 2104 / RFC 8018 здесь же.

use sha2::{Digest, Sha256, Sha512};

const WORDS: &str = include_str!("bip39_english.txt");

fn wordlist() -> Vec<&'static str> {
    WORDS.lines().collect()
}

fn hmac_sha512(key: &[u8], data: &[&[u8]]) -> [u8; 64] {
    let mut k = [0u8; 128];
    if key.len() > 128 {
        k[..64].copy_from_slice(&Sha512::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha512::new();
    inner.update(k.map(|b| b ^ 0x36));
    for d in data {
        inner.update(d);
    }
    let mut outer = Sha512::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

/// PBKDF2-HMAC-SHA512, один блок (64 байта) — ровно столько нужно BIP39.
fn pbkdf2_sha512(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 64] {
    let mut u = hmac_sha512(password, &[salt, &1u32.to_be_bytes()]);
    let mut t = u;
    for _ in 1..rounds {
        u = hmac_sha512(password, &[&u]);
        for (a, b) in t.iter_mut().zip(u) {
            *a ^= b;
        }
    }
    t
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MnemonicError {
    /// Слов не 12 и не 24.
    WordCount,
    /// Такого слова нет в списке BIP39.
    UnknownWord(String),
    /// Слова есть, но контрольная сумма не сходится — опечатка или слова переставлены.
    Checksum,
}

/// Слова из случайности (16 байт → 12 слов, 32 байта → 24 слова).
pub fn mnemonic_from_entropy(entropy: &[u8]) -> String {
    let cs_bits = entropy.len() * 8 / 32;
    let sum = Sha256::digest(entropy);
    let bit = |i: usize| -> u32 {
        let byte = if i < entropy.len() * 8 { entropy[i / 8] } else { sum[(i - entropy.len() * 8) / 8] };
        u32::from((byte >> (7 - i % 8)) & 1)
    };
    let list = wordlist();
    (0..(entropy.len() * 8 + cs_bits) / 11)
        .map(|w| list[(0..11).fold(0, |acc, b| (acc << 1) | bit(w * 11 + b)) as usize])
        .collect::<Vec<_>>()
        .join(" ")
}

/// Новые 12 слов из случайности операционной системы.
pub fn new_mnemonic() -> String {
    let mut e = [0u8; 16];
    getrandom::fill(&mut e).expect("случайность операционной системы");
    mnemonic_from_entropy(&e)
}

/// Новые 24 слова (32 байта случайности) — для кошельков с крупными суммами, например фонда.
pub fn new_mnemonic_24() -> String {
    let mut e = [0u8; 32];
    getrandom::fill(&mut e).expect("случайность операционной системы");
    mnemonic_from_entropy(&e)
}

/// Проверить слова (список и контрольная сумма); вернуть исходную случайность.
pub fn mnemonic_entropy(phrase: &str) -> Result<Vec<u8>, MnemonicError> {
    let list = wordlist();
    let words: Vec<&str> = phrase.split_whitespace().collect();
    if words.len() != 12 && words.len() != 24 {
        return Err(MnemonicError::WordCount);
    }
    let mut bits = Vec::with_capacity(words.len() * 11);
    for w in &words {
        let lower = w.to_lowercase();
        let i = list.binary_search(&lower.as_str()).map_err(|_| MnemonicError::UnknownWord(lower.clone()))?;
        bits.extend((0..11).rev().map(|b| (i >> b) & 1 == 1));
    }
    let ent_bits = words.len() * 11 * 32 / 33;
    let entropy: Vec<u8> = bits[..ent_bits].chunks(8).map(|c| c.iter().fold(0u8, |a, &b| (a << 1) | u8::from(b))).collect();
    if mnemonic_from_entropy(&entropy).split(' ').ne(words.iter().map(|w| w.to_lowercase())) {
        return Err(MnemonicError::Checksum);
    }
    Ok(entropy)
}

/// Seed BIP39 (64 байта) из слов и необязательного пароля. Слова сначала проверяются.
pub fn mnemonic_to_seed(phrase: &str, passphrase: &str) -> Result<[u8; 64], MnemonicError> {
    mnemonic_entropy(phrase)?;
    let norm = phrase.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join(" ");
    Ok(pbkdf2_sha512(norm.as_bytes(), format!("mnemonic{passphrase}").as_bytes(), 2048))
}

/// SLIP-0010 для Ed25519: секрет ключа по пути (все уровни hardened). Возвращает (секрет, chain code).
pub fn slip10_ed25519(seed: &[u8], path: &[u32]) -> ([u8; 32], [u8; 32]) {
    let i = hmac_sha512(b"ed25519 seed", &[seed]);
    let (mut k, mut c): ([u8; 32], [u8; 32]) = (i[..32].try_into().expect("32"), i[32..].try_into().expect("32"));
    for &index in path {
        let i = hmac_sha512(&c, &[&[0], &k, &(index | 0x8000_0000).to_be_bytes()]);
        k = i[..32].try_into().expect("32");
        c = i[32..].try_into().expect("32");
    }
    (k, c)
}

// ------------------------------------------------------------------ bech32m (BIP-350)

const CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
const BECH32M_CONST: u32 = 0x2bc8_30a3;

fn polymod(values: impl Iterator<Item = u8>) -> u32 {
    const GEN: [u32; 5] = [0x3b6a_57b2, 0x2650_8e6d, 0x1ea1_19fa, 0x3d42_33dd, 0x2a14_62b3];
    values.fold(1u32, |chk, v| {
        let top = chk >> 25;
        let mut c = ((chk & 0x01ff_ffff) << 5) ^ u32::from(v);
        for (i, g) in GEN.iter().enumerate() {
            if (top >> i) & 1 == 1 {
                c ^= g;
            }
        }
        c
    })
}

fn hrp_expand(hrp: &[u8]) -> Vec<u8> {
    hrp.iter().map(|c| c >> 5).chain([0]).chain(hrp.iter().map(|c| c & 31)).collect()
}

/// Перепаковать биты (8 → 5 или 5 → 8).
fn convert_bits(data: &[u8], from: u32, to: u32, pad: bool) -> Option<Vec<u8>> {
    let (mut acc, mut bits, maxv) = (0u32, 0u32, (1u32 << to) - 1);
    let mut out = Vec::new();
    for &v in data {
        acc = (acc << from) | u32::from(v);
        bits += from;
        while bits >= to {
            bits -= to;
            out.push(((acc >> bits) & maxv) as u8);
        }
    }
    if pad && bits > 0 {
        out.push(((acc << (to - bits)) & maxv) as u8);
    } else if !pad && (bits >= from || (acc << (to - bits)) & maxv != 0) {
        return None;
    }
    Some(out)
}

/// Строка bech32m из HRP и пятибитных значений.
pub fn bech32m_encode(hrp: &str, data5: &[u8]) -> String {
    let h = hrp.as_bytes();
    let pm = polymod(hrp_expand(h).into_iter().chain(data5.iter().copied()).chain([0; 6])) ^ BECH32M_CONST;
    let check = (0..6).map(|i| ((pm >> (5 * (5 - i))) & 31) as u8);
    let body: String = data5.iter().copied().chain(check).map(|v| CHARSET[v as usize] as char).collect();
    format!("{hrp}1{body}")
}

/// Разобрать строку bech32m: (HRP в нижнем регистре, пятибитные значения). Смешанный регистр — ошибка.
pub fn bech32m_decode(s: &str) -> Option<(String, Vec<u8>)> {
    if s.len() > 90 || (s.to_lowercase() != s && s.to_uppercase() != s) {
        return None;
    }
    let s = s.to_lowercase();
    let pos = s.rfind('1')?;
    if pos == 0 || pos + 7 > s.len() || !s.bytes().all(|c| (33..=126).contains(&c)) {
        return None;
    }
    let (hrp, data) = (&s[..pos], &s[pos + 1..]);
    let values: Vec<u8> = data.bytes().map(|c| CHARSET.iter().position(|&x| x == c).map(|p| p as u8)).collect::<Option<_>>()?;
    if polymod(hrp_expand(hrp.as_bytes()).into_iter().chain(values.iter().copied())) != BECH32M_CONST {
        return None;
    }
    Some((hrp.to_string(), values[..values.len() - 6].to_vec()))
}

/// HRP адресов Cynix (SPEC 1).
pub const ADDRESS_HRP: &str = "m";

/// Адрес из публичного ключа: 60 символов, нижний регистр (в интерфейсе — верхний, оба валидны).
pub fn address(public: &[u8; 32]) -> String {
    bech32m_encode(ADDRESS_HRP, &convert_bits(public, 8, 5, true).expect("8 → 5 бит всегда возможно"))
}

/// Публичный ключ из адреса; чужой HRP, опечатка или не 32 байта — `None`.
pub fn parse_address(s: &str) -> Option<[u8; 32]> {
    let (hrp, data) = bech32m_decode(s.trim())?;
    if hrp != ADDRESS_HRP {
        return None;
    }
    convert_bits(&data, 5, 8, false)?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn bip39_trezor_vectors() {
        let cases = [
            ("00000000000000000000000000000000", "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about", "c55257c360c07c72029aebc1b53c05ed0362ada38ead3e3e9efa3708e53495531f09a6987599d18264c1e1c92f2cf141630c7a3c4ab7c81b2f001698e7463b04"),
            ("7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f", "legal winner thank year wave sausage worth useful legal winner thank yellow", "2e8905819b8723fe2c1d161860e5ee1830318dbf49a83bd451cfb8440c28bd6fa457fe1296106559a3c80937a1c1069be3a3a5bd381ee6260e8d9739fce1f607"),
            ("0000000000000000000000000000000000000000000000000000000000000000", "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art", "bda85446c68413707090a52022edd26a1c9462295029f2e60cd7c4f2bbd3097170af7a4d73245cafa9c3cca8d561a7c3de6f5d4a10be8ed2a5e608d68f92fcc8"),
        ];
        for (ent, words, seed) in cases {
            let e: Vec<u8> = (0..ent.len() / 2).map(|i| u8::from_str_radix(&ent[i * 2..i * 2 + 2], 16).unwrap()).collect();
            assert_eq!(mnemonic_from_entropy(&e), words);
            assert_eq!(mnemonic_entropy(words).unwrap(), e);
            assert_eq!(hex(&mnemonic_to_seed(words, "TREZOR").unwrap()), seed);
        }
    }

    #[test]
    fn bip39_rejects_typos() {
        assert_eq!(mnemonic_entropy("abandon abandon"), Err(MnemonicError::WordCount));
        let typo = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abbout";
        assert_eq!(mnemonic_entropy(typo), Err(MnemonicError::UnknownWord("abbout".into())));
        let swapped = "about abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon";
        assert_eq!(mnemonic_entropy(swapped), Err(MnemonicError::Checksum));
        let fresh = new_mnemonic();
        assert_eq!(fresh.split(' ').count(), 12);
        assert!(mnemonic_entropy(&fresh).is_ok());
        assert_ne!(fresh, new_mnemonic(), "новые слова каждый раз разные");
    }

    #[test]
    fn slip10_ed25519_vector1() {
        let seed: Vec<u8> = (0u8..16).collect();
        let cases: [(&[u32], &str, &str, &str); 6] = [
            (&[], "90046a93de5380a72b5e45010748567d5ea02bbf6522f979e05c0d8d8ca9fffb", "2b4be7f19ee27bbf30c667b642d5f4aa69fd169872f8fc3059c08ebae2eb19e7", "a4b2856bfec510abab89753fac1ac0e1112364e7d250545963f135f2a33188ed"),
            (&[0], "8b59aa11380b624e81507a27fedda59fea6d0b779a778918a2fd3590e16e9c69", "68e0fe46dfb67e368c75379acec591dad19df3cde26e63b93a8e704f1dade7a3", "8c8a13df77a28f3445213a0f432fde644acaa215fc72dcdf300d5efaa85d350c"),
            (&[0, 1], "a320425f77d1b5c2505a6b1b27382b37368ee640e3557c315416801243552f14", "b1d0bad404bf35da785a64ca1ac54b2617211d2777696fbffaf208f746ae84f2", "1932a5270f335bed617d5b935c80aedb1a35bd9fc1e31acafd5372c30f5c1187"),
            (&[0, 1, 2], "2e69929e00b5ab250f49c3fb1c12f252de4fed2c1db88387094a0f8c4c9ccd6c", "92a5b23c0b8a99e37d07df3fb9966917f5d06e02ddbd909c7e184371463e9fc9", "ae98736566d30ed0e9d2f4486a64bc95740d89c7db33f52121f8ea8f76ff0fc1"),
            (&[0, 1, 2, 2], "8f6d87f93d750e0efccda017d662a1b31a266e4a6f5993b15f5c1f07f74dd5cc", "30d1dc7e5fc04c31219ab25a27ae00b50f6fd66622f6e9c913253d6511d1e662", "8abae2d66361c879b900d204ad2cc4984fa2aa344dd7ddc46007329ac76c429c"),
            (&[0, 1, 2, 2, 1_000_000_000], "68789923a0cac2cd5a29172a475fe9e0fb14cd6adb5ad98a3fa70333e7afa230", "8f94d394a8e8fd6b1bc2f3f49f5c47e385281d5c17e65324b0f62483e37e8793", "3c24da049451555d51a7014a37337aa4e12d41e485abccfa46b47dfb2af54b7a"),
        ];
        for (path, chain, private, public) in cases {
            let (k, c) = slip10_ed25519(&seed, path);
            assert_eq!(hex(&c), chain);
            assert_eq!(hex(&k), private);
            assert_eq!(hex(&crate::Keypair::from_secret(&k).public()), public);
        }
    }

    #[test]
    fn bech32m_bip350_valid_strings() {
        for s in [
            "A1LQFN3A",
            "a1lqfn3a",
            "an83characterlonghumanreadablepartthatcontainsthetheexcludedcharactersbioandnumber11sg7hg6",
            "abcdef1l7aum6echk45nj3s0wdvt2fg8x9yrzpqzd3ryx",
            "11llllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllludsr8",
            "split1checkupstagehandshakeupstreamerranterredcaperredlc445v",
            "?1v759aa",
        ] {
            let (hrp, data) = bech32m_decode(s).unwrap_or_else(|| panic!("{s} валиден"));
            assert_eq!(bech32m_encode(&hrp, &data), s.to_lowercase());
        }
        assert!(bech32m_decode("A1LqFN3A").is_none(), "смешанный регистр");
    }

    #[test]
    fn address_is_60_chars_and_roundtrips() {
        let key = [7u8; 32];
        let a = address(&key);
        assert_eq!(a.len(), 60);
        assert!(a.starts_with("m1"));
        assert_eq!(parse_address(&a), Some(key));
        assert_eq!(parse_address(&a.to_uppercase()), Some(key), "верхний регистр тоже валиден");
        let mut typo = a.into_bytes();
        typo[10] = if typo[10] == b'q' { b'p' } else { b'q' };
        assert_eq!(parse_address(&String::from_utf8(typo).unwrap()), None, "опечатка ловится");
    }
}
