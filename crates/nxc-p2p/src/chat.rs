//! Записка чата сделки (SPEC 4.5, J-127): что кошельки кладут на узлы, а узлы хранят и пересылают.
//!
//! ```text
//! offer [32] | from [32] | вид u8 | время unix u64 | подпись [64] | данные
//! ```
//! Подпись — ключом кошелька участника: посторонний не может ни писать в чужой чат, ни раздуть его,
//! чтобы сообщения быстрее удалились. Вид 0 — открытый ключ чата, 1 — зашифрованное сообщение.

use nxc_crypto::{Hash, Keypair, PublicKey, SignatureBytes, verify};

pub const KEY: u8 = 0;
pub const MESSAGE: u8 = 1;
const HEAD: usize = 32 + 32 + 1 + 8 + 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub offer: Hash,
    pub from: PublicKey,
    pub kind: u8,
    pub time: u64,
    pub data: Vec<u8>,
    signature: SignatureBytes,
}

fn signed(offer: &Hash, from: &PublicKey, kind: u8, time: u64, data: &[u8]) -> Vec<u8> {
    [b"cynix-chat-note-v1", &offer[..], from, &[kind], &time.to_le_bytes(), data].concat()
}

impl Note {
    pub fn new(wallet: &Keypair, offer: Hash, kind: u8, time: u64, data: Vec<u8>) -> Self {
        let from = wallet.public();
        let signature = wallet.sign(&signed(&offer, &from, kind, time, &data));
        Self { offer, from, kind, time, data, signature }
    }

    pub fn encode(&self) -> Vec<u8> {
        [&self.offer[..], &self.from, &[self.kind], &self.time.to_le_bytes(), &self.signature, &self.data].concat()
    }

    /// Разбор без проверки подписи: она дороже, узел сначала смотрит, нужна ли ему записка.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let data = b.get(HEAD..)?.to_vec();
        let kind = b[64];
        if kind > MESSAGE {
            return None;
        }
        Some(Self { offer: b[..32].try_into().ok()?, from: b[32..64].try_into().ok()?, kind, time: u64::from_le_bytes(b[65..73].try_into().ok()?), signature: b[73..HEAD].try_into().ok()?, data })
    }

    pub fn signature_ok(&self) -> bool {
        verify(&self.from, &signed(&self.offer, &self.from, self.kind, self.time, &self.data), &self.signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_roundtrip_and_signature_covers_everything() {
        let n = Note::new(&Keypair::from_secret(&[1; 32]), [7; 32], MESSAGE, 1_000, vec![1, 2, 3]);
        let b = n.encode();
        assert_eq!(Note::decode(&b), Some(n.clone()));
        assert!(n.signature_ok());
        assert_eq!(Note::decode(&b[..HEAD - 1]), None);
        for i in 0..b.len() {
            let mut x = b.clone();
            x[i] ^= 1;
            assert!(Note::decode(&x).is_none_or(|n| !n.signature_ok()), "байт {i}");
        }
    }
}
