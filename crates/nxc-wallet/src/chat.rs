//! Чат сделки рынка (J-084, SPEC 4.5).
//!
//! - У кошелька есть ключ чата X25519 (из слов кошелька). Его открытая часть публикуется в ящике
//!   сделки на узлах с подписью ключом кошелька — подменить её нельзя: узел и другие кошельки
//!   проверяют подпись по адресу автора или принявшего.
//! - Общий ключ двух участников — X25519 (Диффи — Хеллман); никто третий, включая узлы, его не знает.
//! - Сообщения идут через ящики узлов (они пересылают их друг другу), а не напрямую: прямое
//!   соединение часто не проходит через домашние роутеры. Узел видит только шифр.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use nxc_crypto::{Keypair, PublicKey, hash_parts, verify};
use x25519_dalek::{PublicKey as XPublic, StaticSecret};

/// Ключ чата кошелька — из его слов.
pub fn secret(words: &str) -> StaticSecret {
    StaticSecret::from(hash_parts(&[b"cynix-chat-x25519-v1", words.as_bytes()]))
}

/// Ящик с ключами участников сделки и ящик сообщений одного участника.
pub fn key_box(offer: &[u8; 32]) -> [u8; 32] {
    hash_parts(&[b"chat-keys", offer])
}

pub fn msg_box(offer: &[u8; 32], from: &PublicKey) -> [u8; 32] {
    hash_parts(&[b"chat-msgs", offer, from])
}

fn signed(kind: &[u8], offer: &[u8; 32], payload: &[u8]) -> Vec<u8> {
    [kind, offer, payload].concat()
}

/// Записка «мой ключ чата»: от кого (32), ключ X25519 (32), подпись (64).
pub fn key_note(wallet: &Keypair, offer: &[u8; 32], secret: &StaticSecret) -> Vec<u8> {
    let public = XPublic::from(secret).to_bytes();
    let sig = wallet.sign(&signed(b"key", offer, &public));
    [&wallet.public()[..], &public, &sig].concat()
}

/// Ключ чата участника `who` из записок ящика ключей (подпись проверена).
pub fn find_key(items: &[Vec<u8>], offer: &[u8; 32], who: &PublicKey) -> Option<[u8; 32]> {
    items.iter().find_map(|b| {
        if b.len() != 128 || b[..32] != who[..] {
            return None;
        }
        let public: [u8; 32] = b[32..64].try_into().ok()?;
        let sig: [u8; 64] = b[64..].try_into().ok()?;
        verify(who, &signed(b"key", offer, &public), &sig).then_some(public)
    })
}

fn shared(secret: &StaticSecret, peer: &[u8; 32], offer: &[u8; 32]) -> [u8; 32] {
    let dh = secret.diffie_hellman(&XPublic::from(*peer));
    hash_parts(&[b"cynix-chat-session", dh.as_bytes(), offer])
}

/// Зашифрованное сообщение: случайный номер (12) и шифр.
pub fn seal(secret: &StaticSecret, peer: &[u8; 32], offer: &[u8; 32], text: &str) -> Vec<u8> {
    let key = shared(secret, peer, offer);
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).expect("случайность ОС");
    let body = ChaCha20Poly1305::new(Key::from_slice(&key)).encrypt(Nonce::from_slice(&nonce), text.as_bytes()).expect("шифрование в памяти не падает");
    [&nonce[..], &body].concat()
}

/// (номер сообщения, текст); чужое или испорченное — `None`.
pub fn open(secret: &StaticSecret, peer: &[u8; 32], offer: &[u8; 32], data: &[u8]) -> Option<([u8; 12], String)> {
    let key = shared(secret, peer, offer);
    let nonce: [u8; 12] = data.get(..12)?.try_into().ok()?;
    let plain = ChaCha20Poly1305::new(Key::from_slice(&key)).decrypt(Nonce::from_slice(&nonce), &data[12..]).ok()?;
    Some((nonce, String::from_utf8(plain).ok()?))
}

/// Ящик отметок «автор предложения в сети» (J-091).
pub fn presence_box(offer: &[u8; 32]) -> [u8; 32] {
    hash_parts(&[b"offer-online", offer])
}

/// Отметка «я в сети»: время (8) и подпись автора (64). Время разное — узел не считает её повтором.
pub fn presence_note(wallet: &Keypair, offer: &[u8; 32], unix: u64) -> Vec<u8> {
    let sig = wallet.sign(&signed(b"online", offer, &unix.to_le_bytes()));
    [&unix.to_le_bytes()[..], &sig].concat()
}

/// Автор `owner` отмечался не раньше `since` (подпись проверена). Узел и так хранит записки 120 с.
pub fn is_online(items: &[Vec<u8>], offer: &[u8; 32], owner: &PublicKey, since: u64) -> bool {
    items.iter().any(|b| {
        b.len() == 72
            && b[..8].try_into().map(u64::from_le_bytes).is_ok_and(|t| t >= since)
            && b[8..].try_into().is_ok_and(|sig: [u8; 64]| verify(owner, &signed(b"online", offer, &b[..8]), &sig))
    })
}

/// Служебные сообщения сделки в чате: продавец подтвердил покупателя, покупатель выполнил условия.
pub const ACCEPT: &str = "#cynix:accept#";
pub const PAID: &str = "#cynix:paid#";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_wallets_chat_and_stranger_cannot() {
        let (a, b, c) = (Keypair::from_secret(&[1; 32]), Keypair::from_secret(&[2; 32]), Keypair::from_secret(&[3; 32]));
        let (sa, sb, sc) = (secret("a"), secret("b"), secret("c"));
        let offer = [7; 32];
        let keys = vec![key_note(&a, &offer, &sa), key_note(&b, &offer, &sb)];
        let (ka, kb) = (find_key(&keys, &offer, &a.public()).unwrap(), find_key(&keys, &offer, &b.public()).unwrap());
        let m = seal(&sa, &kb, &offer, "привет, монеты пришли");
        assert_eq!(open(&sb, &ka, &offer, &m).unwrap().1, "привет, монеты пришли");
        // Чужой не прочтёт, а подменённый ключ (подпись не та) не принимается.
        let kc = XPublic::from(&sc).to_bytes();
        assert!(open(&sc, &ka, &offer, &m).is_none());
        let mut fake = key_note(&c, &offer, &sc);
        fake[..32].copy_from_slice(&b.public());
        assert_eq!(find_key(&[fake], &offer, &b.public()), None);
        assert_ne!(kc, kb);
        let n = presence_note(&a, &offer, 1000);
        assert!(is_online(std::slice::from_ref(&n), &offer, &a.public(), 900));
        assert!(!is_online(std::slice::from_ref(&n), &offer, &a.public(), 1001), "старая отметка не считается");
        assert!(!is_online(&[n], &offer, &b.public(), 0), "чужая подпись не считается");
    }
}
