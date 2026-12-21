//! Файл кошелька, зашифрованный паролем (J-045).
//!
//! ```text
//! "NXCW1" | соль 16 | nonce 12 | ChaCha20-Poly1305(слова) с тегом 16
//! ключ = Argon2id(пароль, соль; 64 МБ памяти, 3 прохода, 1 поток) → 32 байта
//! ```
//! Argon2id нарочно медленный и прожорливый по памяти: перебор паролей на видеокартах
//! становится дорогим. Тег Poly1305 ловит и неверный пароль, и испорченный файл.

use argon2::{Algorithm, Argon2, Params as ArgonParams, Version};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};

const MAGIC: &[u8; 5] = b"NXCW1";
/// Файл с двумя паролями (J-109): открывается, только если верны оба.
const MAGIC2: &[u8; 5] = b"NXCW2";
const SALT: usize = 16;
const NONCE: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeystoreError {
    /// Не наш формат (или файл старого вида со словами открытым текстом).
    NotEncrypted,
    /// Неверный пароль или файл испорчен.
    WrongPassword,
}

fn key(password: &str, salt: &[u8]) -> Key {
    let params = ArgonParams::new(64 * 1024, 3, 1, Some(32)).expect("параметры Argon2 верны");
    let mut out = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .expect("Argon2: длины верны");
    out.into()
}

/// Зашифровать слова паролем.
pub fn encrypt(words: &str, password: &str) -> Vec<u8> {
    seal(MAGIC, words, password)
}

/// Два пароля (J-109): ключ из обоих сразу — подобрать их по одному нельзя. Удобно, когда
/// пароли знают два разных человека (кошелёк фонда): открыть может только пара.
pub fn encrypt_two(words: &str, first: &str, second: &str) -> Vec<u8> {
    seal(MAGIC2, words, &both(first, second))
}

fn both(first: &str, second: &str) -> String {
    format!("{first}\u{0}{second}")
}

/// Нужен ли этому файлу второй пароль.
pub fn needs_two(file: &[u8]) -> bool {
    file.starts_with(MAGIC2)
}

pub fn decrypt_two(file: &[u8], first: &str, second: &str) -> Result<String, KeystoreError> {
    if !needs_two(file) {
        return Err(KeystoreError::NotEncrypted);
    }
    decrypt(file, &both(first, second))
}

fn seal(magic: &[u8; 5], words: &str, password: &str) -> Vec<u8> {
    let mut salt = [0u8; SALT];
    let mut nonce = [0u8; NONCE];
    getrandom::fill(&mut salt).expect("случайность ОС");
    getrandom::fill(&mut nonce).expect("случайность ОС");
    let cipher = ChaCha20Poly1305::new(&key(password, &salt));
    let body = cipher.encrypt(Nonce::from_slice(&nonce), words.as_bytes()).expect("шифрование в памяти не падает");
    [&magic[..], &salt, &nonce, &body].concat()
}

pub fn is_encrypted(file: &[u8]) -> bool {
    file.starts_with(MAGIC) || file.starts_with(MAGIC2)
}

/// Расшифровать слова.
pub fn decrypt(file: &[u8], password: &str) -> Result<String, KeystoreError> {
    if !is_encrypted(file) || file.len() < MAGIC.len() + SALT + NONCE + 16 {
        return Err(KeystoreError::NotEncrypted);
    }
    let (salt, rest) = file[MAGIC.len()..].split_at(SALT);
    let (nonce, body) = rest.split_at(NONCE);
    let plain = ChaCha20Poly1305::new(&key(password, salt))
        .decrypt(Nonce::from_slice(nonce), body)
        .map_err(|_| KeystoreError::WrongPassword)?;
    String::from_utf8(plain).map_err(|_| KeystoreError::WrongPassword)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_wrong_password_and_tamper() {
        let words = "legal winner thank year wave sausage worth useful legal winner thank yellow";
        let f = encrypt(words, "пароль 123");
        assert!(is_encrypted(&f));
        assert!(!f.windows(5).any(|w| w == b"legal"), "слов открытым текстом нет");
        assert_eq!(decrypt(&f, "пароль 123").unwrap(), words);
        assert_eq!(decrypt(&f, "пароль 124"), Err(KeystoreError::WrongPassword));
        let mut bad = f.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(decrypt(&bad, "пароль 123"), Err(KeystoreError::WrongPassword), "порча файла ловится");
        assert_ne!(encrypt(words, "пароль 123"), f, "соль и nonce каждый раз новые");
        assert_eq!(decrypt(words.as_bytes(), "x"), Err(KeystoreError::NotEncrypted));
        // Два пароля: нужны оба и в том же порядке; один (даже верный) — не подходит.
        let t = encrypt_two(words, "первый 1", "второй 2");
        assert!(is_encrypted(&t) && needs_two(&t) && !needs_two(&f));
        assert_eq!(decrypt_two(&t, "первый 1", "второй 2").unwrap(), words);
        assert_eq!(decrypt_two(&t, "первый 1", "второй 3"), Err(KeystoreError::WrongPassword));
        assert_eq!(decrypt_two(&t, "второй 2", "первый 1"), Err(KeystoreError::WrongPassword));
        assert_eq!(decrypt(&t, "первый 1"), Err(KeystoreError::WrongPassword));
    }
}
