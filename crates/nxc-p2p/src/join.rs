//! Заявка на вход в сейф (SPEC 2.6): её хранят узлы, пока участники сейфа не одобрят.
//!
//! ```text
//! сейф [32] | кто [32] | время unix u64 | согласие [64] | подпись [64] | имя
//! ```
//! `согласие` потом попадает в блок: без него человека нельзя записать в чужой сейф.

use nxc_crypto::{Hash, Keypair, PublicKey, SignatureBytes, verify};

const HEAD: usize = 32 + 32 + 8 + 64 + 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Join {
    pub vault: Hash,
    pub key: PublicKey,
    pub time: u64,
    pub consent: SignatureBytes,
    signature: SignatureBytes,
    pub name: String,
}

fn signed(vault: &Hash, key: &PublicKey, time: u64, consent: &SignatureBytes, name: &str) -> Vec<u8> {
    [b"cynix-join-note", &vault[..], key, &time.to_le_bytes(), consent, name.as_bytes()].concat()
}

impl Join {
    /// `consent` — подпись `nxc_chain::tx::sign_consent`.
    pub fn new(wallet: &Keypair, vault: Hash, time: u64, consent: SignatureBytes, name: String) -> Self {
        let key = wallet.public();
        let signature = wallet.sign(&signed(&vault, &key, time, &consent, &name));
        Self { vault, key, time, consent, signature, name }
    }

    pub fn encode(&self) -> Vec<u8> {
        [&self.vault[..], &self.key, &self.time.to_le_bytes(), &self.consent, &self.signature, self.name.as_bytes()].concat()
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        let name = String::from_utf8(b.get(HEAD..)?.to_vec()).ok()?;
        Some(Self {
            vault: b[..32].try_into().ok()?,
            key: b[32..64].try_into().ok()?,
            time: u64::from_le_bytes(b[64..72].try_into().ok()?),
            consent: b[72..136].try_into().ok()?,
            signature: b[136..HEAD].try_into().ok()?,
            name,
        })
    }

    pub fn signature_ok(&self) -> bool {
        verify(&self.key, &signed(&self.vault, &self.key, self.time, &self.consent, &self.name), &self.signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_roundtrip_and_signature() {
        let j = Join::new(&Keypair::from_secret(&[1; 32]), [2; 32], 7, [3; 64], "Аня".into());
        assert_eq!(Join::decode(&j.encode()), Some(j.clone()));
        assert!(j.signature_ok());
        for bad in [Join { vault: [9; 32], ..j.clone() }, Join { name: "Б".into(), ..j.clone() }, Join { time: 8, ..j.clone() }, Join { key: [5; 32], ..j.clone() }] {
            assert!(!bad.signature_ok());
        }
        assert!(Join::decode(&j.encode()[..HEAD - 1]).is_none());
    }
}
