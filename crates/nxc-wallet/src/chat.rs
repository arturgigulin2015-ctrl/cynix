//! Чат сделки рынка (J-084, SPEC 4.5).
//!
//! - У кошелька есть ключ чата X25519 (из слов кошелька). Его открытая часть лежит на узлах запиской
//!   с подписью ключом кошелька — подменить её нельзя: подпись проверяется по адресу участника сделки.
//! - Общий ключ двух участников — X25519 (Диффи — Хеллман); никто третий, включая узлы, его не знает.
//! - Сообщения идут через узлы, а не напрямую: прямое соединение часто не проходит через домашние
//!   роутеры, и собеседник может быть не в сети. Узлы хранят шифр до 7 дней (J-127), в цепь он не пишется.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use nxc_p2p::chat::{KEY, MESSAGE, Note};
use nxc_crypto::{Keypair, PublicKey, hash_parts, verify};
use x25519_dalek::{PublicKey as XPublic, StaticSecret};

/// Ключ чата кошелька — из его слов.
pub fn secret(words: &str) -> StaticSecret {
    StaticSecret::from(hash_parts(&[b"cynix-chat-x25519-v1", words.as_bytes()]))
}

fn signed(kind: &[u8], offer: &[u8; 32], payload: &[u8]) -> Vec<u8> {
    [kind, offer, payload].concat()
}

/// Записка «мой ключ чата».
pub fn key_note(wallet: &Keypair, offer: &[u8; 32], secret: &StaticSecret, unix: u64) -> Note {
    Note::new(wallet, *offer, KEY, unix, XPublic::from(secret).to_bytes().to_vec())
}

/// Разобрать записки узла по этой сделке: чужие сделки и неверные подписи отбрасываются.
pub fn verified(items: &[Vec<u8>], offer: &[u8; 32]) -> Vec<Note> {
    items.iter().filter_map(|b| Note::decode(b)).filter(|n| n.offer == *offer && n.signature_ok()).collect()
}

/// Ключ чата участника `who`.
pub fn find_key(notes: &[Note], who: &PublicKey) -> Option<[u8; 32]> {
    notes.iter().find(|n| n.kind == KEY && n.from == *who).and_then(|n| n.data[..].try_into().ok())
}

/// Ключ сообщений от `from`: у каждого направления свой, поэтому своё же сообщение, подложенное
/// обратно, не откроется как сообщение собеседника (J-126).
fn shared(secret: &StaticSecret, peer: &[u8; 32], from: &[u8; 32], offer: &[u8; 32]) -> [u8; 32] {
    let dh = secret.diffie_hellman(&XPublic::from(*peer));
    hash_parts(&[b"cynix-chat-session-v2", dh.as_bytes(), from, offer])
}

/// Зашифрованное сообщение с подписью; данные — случайный номер (12) и шифр.
pub fn seal(wallet: &Keypair, secret: &StaticSecret, peer: &[u8; 32], offer: &[u8; 32], unix: u64, text: &str) -> Note {
    let key = shared(secret, peer, &XPublic::from(secret).to_bytes(), offer);
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).expect("случайность ОС");
    let body = ChaCha20Poly1305::new(Key::from_slice(&key)).encrypt(Nonce::from_slice(&nonce), text.as_bytes()).expect("шифрование в памяти не падает");
    Note::new(wallet, *offer, MESSAGE, unix, [&nonce[..], &body].concat())
}

/// (номер сообщения, текст); чужое или испорченное — `None`. Своё сообщение (`mine`) тоже
/// открывается: так переписка восстанавливается с узла после перезапуска кошелька.
pub fn open(secret: &StaticSecret, peer: &[u8; 32], note: &Note, mine: bool) -> Option<([u8; 12], String)> {
    let me = XPublic::from(secret).to_bytes();
    let key = shared(secret, peer, if mine { &me } else { peer }, &note.offer);
    let nonce: [u8; 12] = note.data.get(..12)?.try_into().ok()?;
    let plain = ChaCha20Poly1305::new(Key::from_slice(&key)).decrypt(Nonce::from_slice(&nonce), &note.data[12..]).ok()?;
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

/// Сообщение не длиннее стольких байт.
pub const MAX_TEXT: usize = 400;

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
        let keys = verified(&[key_note(&a, &offer, &sa, 1).encode(), key_note(&b, &offer, &sb, 1).encode()], &offer);
        let (ka, kb) = (find_key(&keys, &a.public()).unwrap(), find_key(&keys, &b.public()).unwrap());
        let m = seal(&a, &sa, &kb, &offer, 5, "привет, монеты пришли");
        assert_eq!(open(&sb, &ka, &m, false).unwrap().1, "привет, монеты пришли");
        assert_eq!(open(&sa, &kb, &m, true).unwrap().1, "привет, монеты пришли", "своё — после перезапуска");
        assert!(open(&sa, &kb, &m, false).is_none(), "своё не выдать за сообщение собеседника");
        assert!(open(&sc, &ka, &m, false).is_none(), "чужой не прочтёт");
        // Подменённый ключ (подпись не та) и записка другой сделки не принимаются.
        let mut fake = key_note(&c, &offer, &sc, 1).encode();
        fake[32..64].copy_from_slice(&b.public());
        assert!(verified(&[fake, key_note(&b, &[8; 32], &sb, 1).encode()], &offer).is_empty());
        // Самое длинное сообщение проходит через узел.
        let long = seal(&a, &sa, &kb, &offer, 5, &"я".repeat(MAX_TEXT / 2));
        assert!(long.data.len() as u64 <= nxc_consensus::params::MAINNET.chat_item_bytes);
        let n = presence_note(&a, &offer, 1000);
        assert!(is_online(std::slice::from_ref(&n), &offer, &a.public(), 900));
        assert!(!is_online(std::slice::from_ref(&n), &offer, &a.public(), 1001), "старая отметка не считается");
        assert!(!is_online(&[n], &offer, &b.public(), 0), "чужая подпись не считается");
    }
}
