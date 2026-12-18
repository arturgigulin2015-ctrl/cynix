//! Криптография Cynix (SPEC 1): хеш BLAKE3-256 и подписи Ed25519.
//!
//! Только обёртка над проверенными библиотеками `blake3` и `ed25519-dalek`:
//! своя реализация криптографии — главный источник уязвимостей (J-026).
//! Подпись проверяется строго (`verify_strict`): у одной транзакции не бывает
//! двух разных валидных подписей.

pub mod wallet_keys;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

pub type Hash = [u8; 32];
pub type PublicKey = [u8; 32];
pub type SignatureBytes = [u8; 64];

/// BLAKE3-256 от данных.
pub fn hash(data: &[u8]) -> Hash {
    *blake3::hash(data).as_bytes()
}

/// BLAKE3-256 от нескольких кусков подряд (без копирования в один буфер).
pub fn hash_parts(parts: &[&[u8]]) -> Hash {
    let mut h = blake3::Hasher::new();
    for p in parts {
        h.update(p);
    }
    *h.finalize().as_bytes()
}

/// Ключ подписи. Создаётся из 32 байт секрета (в кошельке — из seed по SLIP-0010).
#[derive(Clone)]
pub struct Keypair(SigningKey);

impl Keypair {
    pub fn from_secret(secret: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(secret))
    }

    pub fn public(&self) -> PublicKey {
        self.0.verifying_key().to_bytes()
    }

    pub fn sign(&self, message: &[u8]) -> SignatureBytes {
        self.0.sign(message).to_bytes()
    }
}

/// Проверка подписи. Неверный ключ, неверная подпись, «слабый» ключ — `false`.
pub fn verify(public: &PublicKey, message: &[u8], signature: &SignatureBytes) -> bool {
    let Ok(key) = VerifyingKey::from_bytes(public) else { return false };
    key.verify_strict(message, &Signature::from_bytes(signature)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blake3_known_vector() {
        // Официальный вектор BLAKE3: пустой вход.
        let h = hash(b"");
        assert_eq!(h[..4], [0xaf, 0x13, 0x49, 0xb9]);
        assert_eq!(hash_parts(&[b"ab", b"c"]), hash(b"abc"));
    }

    #[test]
    fn sign_and_verify() {
        let k = Keypair::from_secret(&[7; 32]);
        let sig = k.sign(b"cynix");
        assert!(verify(&k.public(), b"cynix", &sig));
        assert!(!verify(&k.public(), b"cynix!", &sig), "другое сообщение");
        let mut bad = sig;
        bad[0] ^= 1;
        assert!(!verify(&k.public(), b"cynix", &bad), "испорченная подпись");
        assert!(!verify(&[0xff; 32], b"cynix", &sig), "мусор вместо ключа");
    }
}
