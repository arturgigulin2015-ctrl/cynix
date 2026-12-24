//! Ethereum, сколько нужно мосту: адреса, подпись разрешения на выпуск (EIP-712), чтение контракта
//! у узла по JSON-RPC. Транзакций мост не отправляет и ETH не держит — разрешение предъявляет сам человек.

use k256::ecdsa::SigningKey;
use serde_json::{Value, json};
use sha3::{Digest, Keccak256};

pub type Address = [u8; 20];
pub type Word = [u8; 32];

pub fn keccak(parts: &[&[u8]]) -> Word {
    let mut h = Keccak256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.strip_prefix("0x").unwrap_or(s);
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok().filter(|_| !s[i..].starts_with('+'))).collect()
}

/// Адрес с большими и малыми буквами по EIP-55 — в них спрятана проверка на опечатку.
pub fn show_address(a: &Address) -> String {
    let low = hex(a);
    let sum = hex(&keccak(&[low.as_bytes()]));
    let mixed: String = low.chars().zip(sum.chars()).map(|(c, s)| if s >= '8' { c.to_ascii_uppercase() } else { c }).collect();
    format!("0x{mixed}")
}

/// Разобрать адрес. Записан вперемешку большими и малыми — контрольная сумма обязана сойтись.
pub fn parse_address(s: &str) -> Option<Address> {
    let body = s.strip_prefix("0x")?;
    let a: Address = unhex(body)?.try_into().ok()?;
    let plain = body.chars().all(|c| !c.is_ascii_uppercase()) || body.chars().all(|c| !c.is_ascii_lowercase());
    (a != [0; 20] && (plain || show_address(&a) == s)).then_some(a)
}

fn word_u64(v: u64) -> Word {
    let mut w = [0; 32];
    w[24..].copy_from_slice(&v.to_be_bytes());
    w
}

fn word_address(a: &Address) -> Word {
    let mut w = [0; 32];
    w[12..].copy_from_slice(a);
    w
}

/// Разрешение выпустить `amount` на `to` за перевод `deposit` в цепи Cynix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mint {
    pub deposit: Word,
    pub to: Address,
    pub amount: u64,
}

impl Mint {
    /// Что подписывает хранитель: разрешение привязано к сети Ethereum и к адресу контракта.
    pub fn digest(&self, chain_id: u64, contract: &Address) -> Word {
        let domain = keccak(&[
            &keccak(&[b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"]),
            &keccak(&[b"Wrapped NXC"]),
            &keccak(&[b"1"]),
            &word_u64(chain_id),
            &word_address(contract),
        ]);
        let body = keccak(&[&keccak(&[b"Mint(bytes32 depositId,address to,uint64 amount)"]), &self.deposit, &word_address(&self.to), &word_u64(self.amount)]);
        keccak(&[b"\x19\x01", &domain, &body])
    }

    /// Данные вызова `mint(...)` для кошелька Ethereum; подписи — по возрастанию адреса хранителя.
    pub fn calldata(&self, signatures: &[[u8; 65]]) -> Vec<u8> {
        let mut b = keccak(&[b"mint(bytes32,address,uint64,bytes[])"])[..4].to_vec();
        for w in [self.deposit, word_address(&self.to), word_u64(self.amount), word_u64(128), word_u64(signatures.len() as u64)] {
            b.extend_from_slice(&w);
        }
        for i in 0..signatures.len() as u64 {
            b.extend_from_slice(&word_u64(signatures.len() as u64 * 32 + i * 128));
        }
        for s in signatures {
            b.extend_from_slice(&word_u64(65));
            b.extend_from_slice(s);
            b.extend_from_slice(&[0; 31]);
        }
        b
    }
}

/// Ключ хранителя.
pub struct Signer(SigningKey);

impl Signer {
    pub fn from_secret(secret: &[u8]) -> Option<Self> {
        SigningKey::from_slice(secret).ok().map(Self)
    }

    pub fn address(&self) -> Address {
        let point = self.0.verifying_key().to_sec1_point(false);
        keccak(&[&point.as_bytes()[1..]])[12..].try_into().expect("20 байт")
    }

    /// Подпись r ‖ s ‖ v (27 или 28), s — малая: иную контракт не примет.
    pub fn sign(&self, digest: &Word) -> [u8; 65] {
        let (sig, v) = self.0.sign_prehash_recoverable(digest);
        let mut out = [0; 65];
        out[..64].copy_from_slice(&sig.to_bytes());
        out[64] = 27 + v.to_byte();
        out
    }
}

/// Событие `Burned` контракта.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Burn {
    pub id: u64,
    pub key: Word,
    pub amount: u64,
}

/// Узел Ethereum и наш контракт на нём. Адрес узла может содержать личный ключ доступа — в журнал не пишем.
pub struct Rpc {
    url: String,
    pub contract: Address,
    agent: ureq::Agent,
}

impl Rpc {
    pub fn new(url: String, contract: Address) -> Self {
        let agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(20))).build().into();
        Self { url, contract, agent }
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
        let text = self
            .agent
            .post(&self.url)
            .header("content-type", "application/json")
            .send(body)
            .and_then(|mut r| r.body_mut().read_to_string())
            .map_err(|e| format!("узел Ethereum не ответил на {method}: {}", e.to_string().replace(&self.url, "<узел>")))?;
        let v: Value = serde_json::from_str(&text).map_err(|_| format!("узел Ethereum: непонятный ответ на {method}"))?;
        match v.get("error") {
            Some(e) if !e.is_null() => Err(format!("узел Ethereum отказал ({method}): {}", e["message"].as_str().unwrap_or("?"))),
            _ => Ok(v["result"].clone()),
        }
    }

    pub fn chain_id(&self) -> Result<u64, String> {
        number(&self.call("eth_chainId", json!([]))?)
    }

    /// Последний блок, которому мост верит: `depth` = `None` — окончательный (`finalized`), иначе на столько ниже вершины.
    pub fn safe_block(&self, depth: Option<u64>) -> Result<Option<u64>, String> {
        match depth {
            Some(d) => Ok(number(&self.call("eth_blockNumber", json!([]))?)?.checked_sub(d)),
            None => {
                let b = self.call("eth_getBlockByNumber", json!(["finalized", false]))?;
                if b.is_null() { Ok(None) } else { number(&b["number"]).map(Some) }
            }
        }
    }

    /// Вызов чтения без аргументов или с одним словом; ответ — слова по 32 байта.
    pub fn read(&self, signature: &str, arg: Option<Word>) -> Result<Vec<Word>, String> {
        let mut data = keccak(&[signature.as_bytes()])[..4].to_vec();
        data.extend_from_slice(arg.as_ref().map_or(&[][..], |a| &a[..]));
        let r = self.call("eth_call", json!([{"to": show_address(&self.contract), "data": format!("0x{}", hex(&data))}, "latest"]))?;
        let b = r.as_str().and_then(unhex).filter(|b| !b.is_empty()).ok_or_else(|| format!("по этому адресу нет контракта моста ({signature})"))?;
        Ok(b.as_chunks::<32>().0.to_vec())
    }

    pub fn read_number(&self, signature: &str) -> Result<u64, String> {
        self.read(signature, None)?.first().and_then(small).ok_or_else(|| format!("контракт: странный ответ на {signature}"))
    }

    pub fn is_signer(&self, a: &Address) -> Result<bool, String> {
        Ok(self.read("isSigner(address)", Some(word_address(a)))?.first().and_then(small) == Some(1))
    }

    /// Сжигания в блоках `from..=to` по порядку.
    pub fn burns(&self, from: u64, to: u64) -> Result<Vec<Burn>, String> {
        let topic = format!("0x{}", hex(&keccak(&[b"Burned(uint256,address,bytes32,uint64)"])));
        let r = self.call("eth_getLogs", json!([{"address": show_address(&self.contract), "fromBlock": format!("0x{from:x}"), "toBlock": format!("0x{to:x}"), "topics": [topic]}]))?;
        let logs = r.as_array().ok_or("узел Ethereum: нет списка событий")?;
        logs.iter()
            .map(|l| {
                let ours = l["address"].as_str().and_then(unhex).is_some_and(|a| a == self.contract) && l["topics"][0].as_str() == Some(&topic) && l["removed"].as_bool() != Some(true);
                let id = l["topics"][1].as_str().and_then(unhex).and_then(|b| small(&b.try_into().ok()?));
                let data = l["data"].as_str().and_then(unhex).filter(|d| d.len() == 64);
                match (ours, id, data) {
                    (true, Some(id), Some(d)) => Ok(Burn { id, key: d[..32].try_into().expect("32 байта"), amount: small(&d[32..].try_into().expect("32 байта")).ok_or("сумма не помещается")? }),
                    _ => Err("узел Ethereum: непонятное событие Burned".into()),
                }
            })
            .collect()
    }
}

/// Число из слова, если помещается в u64.
fn small(w: &Word) -> Option<u64> {
    (w[..24] == [0; 24]).then(|| u64::from_be_bytes(w[24..].try_into().expect("8 байт")))
}

fn number(v: &Value) -> Result<u64, String> {
    v.as_str().and_then(|s| s.strip_prefix("0x")).and_then(|s| u64::from_str_radix(s, 16).ok()).ok_or_else(|| "узел Ethereum: ответ не число".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Числа получены стандартной библиотекой `ethers` из тех же данных.
    #[test]
    fn matches_standard_library() {
        let (a, b) = (Signer::from_secret(&[0x11; 32]).unwrap(), Signer::from_secret(&[0x22; 32]).unwrap());
        assert_eq!(show_address(&a.address()), "0x19E7E376E7C213B7E7e7e46cc70A5dD086DAff2A");
        assert_eq!(show_address(&b.address()), "0x1563915e194D8CfBA1943570603F7606A3115508");
        let m = Mint { deposit: [7; 32], to: [0xcd; 20], amount: 123_456_789 };
        let d = m.digest(11_155_111, &[0xab; 20]);
        assert_eq!(hex(&d), "702e8ed3c6c50a308558f0bb2d723973857e57199060aab6a168ce6ae4acffdc");
        assert_eq!(hex(&a.sign(&d)), "b8e194ba93151a254f1b87bf6e6c085def6d2e708652be9c7801526872770bf7206422a17bb468c918050a73c35024922075462b313bef99cd217efd76a4e3b21c");
        assert_eq!(hex(&keccak(&[&m.calldata(&[a.sign(&d), b.sign(&d)])])), "caf945c0235aaf3a7b6a8478ab7b23c690a0ef59f223e79e97d50f11d9caaf97");
    }

    #[test]
    fn address_typos_are_caught() {
        let s = "0x19E7E376E7C213B7E7e7e46cc70A5dD086DAff2A";
        assert!(parse_address(s).is_some());
        assert_eq!(parse_address(&s.to_lowercase()), parse_address(s));
        for bad in [&s.replace("Aff", "aff"), &s[..41], &s[2..], "0x0000000000000000000000000000000000000000", "", "0xя"] {
            assert_eq!(parse_address(bad), None, "{bad}");
        }
    }
}
