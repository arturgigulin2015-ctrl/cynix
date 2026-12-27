//! Заявка на подарок к запуску (SPEC 3.8, J-153): хозяин тестового кошелька подписывает адрес основной
//! сети. Без подписи чужой человек мог бы записаться за счёт блоков, видимых всем в тестовой цепи.

use nxc_consensus::params::{MAINNET, TESTNET};
use nxc_crypto::{Keypair, PublicKey, verify};

use crate::Wallet;

fn message(main: &PublicKey) -> Vec<u8> {
    [b"cynix-launch-gift", &TESTNET.chain_id.to_le_bytes()[..], main].concat()
}

/// Открытый ключ тех же слов в основной сети.
pub fn main_public(words: &str) -> Option<PublicKey> {
    Wallet::from_words(&MAINNET, words, "", 0, 0).ok().map(|w| w.public)
}

/// Заявка: тестовый ключ, ключ основной сети, подпись — шестнадцатерично.
pub fn claim(test: &Keypair, main: &PublicKey) -> String {
    [&test.public()[..], main, &test.sign(&message(main))].concat().iter().map(|b| format!("{b:02x}")).collect()
}

/// (тестовый ключ, ключ основной сети), если подпись верна.
pub fn check(claim: &str) -> Option<(PublicKey, PublicKey)> {
    if claim.len() != 256 || !claim.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let b: Vec<u8> = (0..128).map(|i| u8::from_str_radix(&claim[2 * i..2 * i + 2], 16)).collect::<Result<_, _>>().ok()?;
    let (test, main): (PublicKey, PublicKey) = (b[..32].try_into().ok()?, b[32..64].try_into().ok()?);
    (nxc_crypto::is_key(&main) && verify(&test, &message(&main), b[64..].try_into().ok()?)).then_some((test, main))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Чужой адрес в заявку не подставить; адрес основной сети — тот, что откроют эти же слова.
    #[test]
    fn claim_is_bound_to_both_keys() {
        let words = nxc_crypto::wallet_keys::new_mnemonic();
        let (t, m) = (Wallet::from_words(&TESTNET, &words, "", 0, 0).unwrap(), Wallet::from_words(&MAINNET, &words, "", 0, 0).unwrap());
        let main = main_public(&words).unwrap();
        assert!(main == m.public && main != t.public);
        let c = claim(t.keypair(), &main);
        assert_eq!(check(&c), Some((t.public, main)));
        let thief = Keypair::from_secret(&[7; 32]).public().iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(check(&format!("{}{thief}{}", &c[..64], &c[128..])), None);
        assert_eq!(check(&c[2..]), None);
        assert_eq!(check(&"ы".repeat(128)), None);
    }
}
