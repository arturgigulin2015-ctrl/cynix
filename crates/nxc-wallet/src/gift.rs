//! Заявка на подарок к запуску (SPEC 3.8, J-153): хозяин тестового кошелька подписывает адрес основной
//! сети. Без подписи чужой человек мог бы записаться за счёт блоков, видимых всем в тестовой цепи.

use nxc_consensus::params::TESTNET;
use nxc_crypto::{Keypair, PublicKey, verify};

fn message(main: &PublicKey) -> Vec<u8> {
    [b"cynix-launch-gift", &TESTNET.chain_id.to_le_bytes()[..], main].concat()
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

    /// Чужой адрес в заявку не подставить.
    #[test]
    fn claim_is_bound_to_both_keys() {
        let (t, main) = (Keypair::from_secret(&[1; 32]), Keypair::from_secret(&[2; 32]).public());
        let c = claim(&t, &main);
        assert_eq!(check(&c), Some((t.public(), main)));
        let thief = Keypair::from_secret(&[7; 32]).public().iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(check(&format!("{}{thief}{}", &c[..64], &c[128..])), None);
        assert_eq!(check(&c[2..]), None);
        assert_eq!(check(&"ы".repeat(128)), None);
    }
}
