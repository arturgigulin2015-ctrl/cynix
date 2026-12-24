//! Книга моста: что пришло в цепи Cynix, что сожжено в Ethereum, что кому отдать и что уже отдано.
//! Чистая логика и файл `book.json`; сеть — в `main.rs`.
//!
//! Главное правило — **не заплатить дважды**. Каждая выплата несёт записку с её номером (`burn:…`,
//! `refund:…`). Подписанный перевод сначала пишется на диск, потом отправляется; после сбоя уходят
//! те же байты с тем же номером счёта — второй раз цепь их не примет. Потерян файл — книга
//! собирается заново из блоков: записки говорят, что уже выплачено.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use nxc_chain::{Block, LIGHT_ALGO, Tx};
use nxc_consensus::Params;
use nxc_crypto::PublicKey;
use serde_json::{Value, json};

use crate::eth::{Address, Burn, Mint, hex, parse_address, unhex};

/// Записка перевода на мост: `eth:0x…` — куда выпустить копию.
pub const TO_ETH: &str = "eth:";

/// Долг моста: кому и сколько (комиссию сети платит получатель — вычитается).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Debt {
    pub to: PublicKey,
    pub amount: u64,
}

/// Подписанная выплата: номер счёта моста и байты транзакции.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payment {
    pub nonce: u64,
    pub tx: Vec<u8>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Book {
    file: Option<PathBuf>,
    /// Чья это книга: мост, контракт, сети. Другие — чужая книга, работать с ней нельзя.
    pub identity: String,
    /// Следующий непрочитанный блок Cynix и хеш предыдущего.
    pub next_height: u64,
    pub last_hash: Option<[u8; 32]>,
    /// Следующий непрочитанный блок Ethereum и номер следующего сжигания.
    pub next_eth: u64,
    pub next_burn: u64,
    pub debts: BTreeMap<String, Debt>,
    pub payments: BTreeMap<String, Payment>,
    pub paid: BTreeSet<String>,
}

impl Book {
    pub fn open(file: PathBuf, identity: &str, start_height: u64, start_eth: u64) -> Result<Self, String> {
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self { file: Some(file), identity: identity.into(), next_height: start_height, next_eth: start_eth, ..Self::default() });
            }
            Err(e) => return Err(format!("не прочитать {}: {e}", file.display())),
        };
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("книга {} испорчена: {e}", file.display()))?;
        let mut b = Self::from_json(&v).ok_or_else(|| format!("книга {} испорчена", file.display()))?;
        if b.identity != identity {
            return Err(format!("книга {} — от другого моста или контракта; возьмите другую папку --dir", file.display()));
        }
        b.file = Some(file);
        Ok(b)
    }

    fn to_json(&self) -> Value {
        json!({
            "identity": self.identity,
            "next_height": self.next_height,
            "last_hash": self.last_hash.map(|h| hex(&h)),
            "next_eth": self.next_eth,
            "next_burn": self.next_burn,
            "debts": self.debts.iter().map(|(k, d)| (k.clone(), json!({"to": hex(&d.to), "amount": d.amount}))).collect::<serde_json::Map<_, _>>(),
            "payments": self.payments.iter().map(|(k, p)| (k.clone(), json!({"nonce": p.nonce, "tx": hex(&p.tx)}))).collect::<serde_json::Map<_, _>>(),
            "paid": self.paid,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let hash = |v: &Value| -> Option<[u8; 32]> { unhex(v.as_str()?)?.try_into().ok() };
        Some(Self {
            file: None,
            identity: v["identity"].as_str()?.into(),
            next_height: v["next_height"].as_u64()?,
            last_hash: if v["last_hash"].is_null() { None } else { Some(hash(&v["last_hash"])?) },
            next_eth: v["next_eth"].as_u64()?,
            next_burn: v["next_burn"].as_u64()?,
            debts: v["debts"].as_object()?.iter().map(|(k, d)| Some((k.clone(), Debt { to: hash(&d["to"])?, amount: d["amount"].as_u64()? }))).collect::<Option<_>>()?,
            payments: v["payments"].as_object()?.iter().map(|(k, p)| Some((k.clone(), Payment { nonce: p["nonce"].as_u64()?, tx: unhex(p["tx"].as_str()?)? }))).collect::<Option<_>>()?,
            paid: v["paid"].as_array()?.iter().map(|x| x.as_str().map(String::from)).collect::<Option<_>>()?,
        })
    }

    /// На диск целиком: во временный файл, дождаться записи, переименовать.
    pub fn save(&self) -> Result<(), String> {
        let Some(f) = &self.file else { return Ok(()) };
        let tmp = f.with_extension("tmp");
        let write = || -> std::io::Result<()> {
            let mut w = std::fs::File::create(&tmp)?;
            std::io::Write::write_all(&mut w, serde_json::to_string_pretty(&self.to_json())?.as_bytes())?;
            w.sync_all()?;
            std::fs::rename(&tmp, f)?;
            f.parent().map_or(Ok(()), |d| std::fs::File::open(d)?.sync_all())
        };
        write().map_err(|e| format!("не записать {}: {e}", f.display()))
    }

    fn owe(&mut self, key: String, debt: Debt) {
        if !self.paid.contains(&key) {
            self.debts.insert(key, debt);
        }
    }

    /// Прочитать надёжный блок Cynix: переводы на мост → разрешения на выпуск (или возврат, если
    /// записка негодная или сумма мала), свои выплаты → отмечены.
    pub fn block(&mut self, p: &Params, bridge: &PublicKey, contract: &Address, b: &Block) -> Result<Vec<Mint>, String> {
        if b.header.height != self.next_height || self.last_hash.is_some_and(|h| h != b.header.prev_hash) {
            return Err(format!("цепь Cynix перестроилась глубже, чем мост ждёт (блок {}). Остановлено: разбираться вручную", b.header.height));
        }
        let mut mints = Vec::new();
        for t in &b.txs {
            let Tx::Transfer(x) = t else { continue };
            let memo = String::from_utf8_lossy(&x.memo);
            if x.from == *bridge {
                if is_payment(&memo) {
                    self.debts.remove(&*memo);
                    self.payments.remove(&*memo);
                    self.paid.insert(memo.into_owned());
                }
            } else if x.to == *bridge {
                let id = t.id();
                match memo.trim().strip_prefix(TO_ETH).and_then(|a| parse_address(a.trim())).filter(|a| a != contract) {
                    Some(to) if x.amount >= p.bridge_min => mints.push(Mint { deposit: id, to, amount: x.amount }),
                    _ => self.owe(format!("refund:{}", hex(&id)), Debt { to: x.from, amount: x.amount }),
                }
            }
        }
        self.next_height += 1;
        self.last_hash = Some(b.header.hash());
        Ok(mints)
    }

    /// Окончательные сжигания из блоков Ethereum до `upto` включительно. Номера обязаны идти
    /// подряд: пропуск значит, что узел Ethereum что-то утаил.
    pub fn burns(&mut self, contract: &Address, list: &[Burn], upto: u64) -> Result<(), String> {
        for b in list {
            if b.id != self.next_burn {
                return Err(format!("сжигание №{} вместо №{} — узел Ethereum отвечает неполно", b.id, self.next_burn));
            }
            self.owe(burn_key(contract, b.id), Debt { to: b.key, amount: b.amount });
            self.next_burn += 1;
        }
        self.next_eth = upto + 1;
        Ok(())
    }

    /// Долги, которых ещё нет в блоках: `confirmed` — сколько переводов моста уже записано.
    pub fn unpaid(&self, confirmed: u64) -> u64 {
        self.debts.iter().filter(|(k, _)| self.payments.get(*k).is_none_or(|p| p.nonce >= confirmed)).map(|(_, d)| d.amount).sum()
    }
}

pub fn burn_key(contract: &Address, id: u64) -> String {
    format!("burn:{}:{id}", hex(contract))
}

pub fn is_payment(memo: &str) -> bool {
    memo.starts_with("burn:") || memo.starts_with("refund:")
}

/// Верхняя надёжная высота: над ней не меньше `need` обычных блоков. `tail` — блоки от вершины вниз.
pub fn safe_height<'a>(tail: impl IntoIterator<Item = &'a Block>, need: u64) -> Option<u64> {
    let mut normal = 0;
    for b in tail {
        if normal >= need {
            return Some(b.header.height);
        }
        normal += u64::from(b.header.algo != LIGHT_ALGO);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxc_chain::Transfer;
    use nxc_chain::block::Header;
    use nxc_consensus::params::REGTEST;
    use nxc_crypto::Keypair;

    const C: Address = [0xab; 20];
    const ETH: &str = "eth:0x19E7E376E7C213B7E7e7e46cc70A5dD086DAff2A";
    const ONE: u64 = 100_000_000;

    fn block(height: u64, prev: [u8; 32], algo: u8, txs: Vec<Tx>) -> Block {
        Block { header: Header { version: 1, height, prev_hash: prev, timestamp: 0, target_rx: [0; 32], target_kp: [0; 32], tx_root: [0; 32], state_root: [0; 32], algo, nonce: 0, pow_extra: [0; 32] }, txs }
    }

    fn send(from: u8, to: PublicKey, amount: u64, nonce: u64, memo: &str) -> Tx {
        Tx::Transfer(Transfer::signed(&Keypair::from_secret(&[from; 32]), 3, nonce, 1, to, amount, memo.as_bytes().to_vec()))
    }

    fn book() -> (Book, PublicKey) {
        (Book { next_height: 5, ..Book::default() }, Keypair::from_secret(&[9; 32]).public())
    }

    #[test]
    fn deposit_becomes_mint_and_bad_one_is_refunded() {
        let (mut k, me) = book();
        let good = send(1, me, 7 * ONE, 0, ETH);
        let txs = vec![good.clone(), send(1, me, ONE - 1, 1, ETH), send(1, me, ONE, 2, "привет"), send(1, me, ONE, 3, &ETH.replace("Aff", "aff")), send(1, me, ONE, 4, &format!("eth:0x{}", hex(&C))), send(1, [3; 32], ONE, 5, ETH)];
        let mints = k.block(&REGTEST, &me, &C, &block(5, [0; 32], 0, txs)).unwrap();
        assert_eq!(mints, [Mint { deposit: good.id(), to: parse_address(&ETH[4..]).unwrap(), amount: 7 * ONE }]);
        assert_eq!(k.debts.len(), 4, "мало, без адреса, опечатка в адресе, адрес самого контракта");
        assert!(k.debts.values().all(|d| d.to == Keypair::from_secret(&[1; 32]).public()));
        assert!(k.block(&REGTEST, &me, &C, &block(6, [1; 32], 0, vec![])).is_err(), "чужая ветка");
        assert!(k.block(&REGTEST, &me, &C, &block(7, k.last_hash.unwrap(), 0, vec![])).is_err(), "пропуск блока");
    }

    #[test]
    fn burn_is_paid_once_even_if_book_is_lost() {
        let (mut k, me) = book();
        let b = |id| Burn { id, key: [4; 32], amount: 3 * ONE };
        k.burns(&C, &[b(0), b(1)], 100).unwrap();
        assert!(k.burns(&C, &[b(3)], 101).is_err(), "узел утаил сжигание");
        assert_eq!((k.next_eth, k.unpaid(0)), (101, 6 * ONE));
        k.payments.insert(burn_key(&C, 0), Payment { nonce: 0, tx: vec![1] });
        assert_eq!((k.unpaid(0), k.unpaid(1)), (6 * ONE, 3 * ONE), "выплата уже в блоке");
        let pay = block(5, [0; 32], 0, vec![send(9, [4; 32], 2 * ONE, 0, &burn_key(&C, 0))]);
        k.block(&REGTEST, &me, &C, &pay).unwrap();
        assert_eq!(k.debts.keys().collect::<Vec<_>>(), [&burn_key(&C, 1)]);
        assert!(k.payments.is_empty());
        // Книга потеряна: блоки прочитаны заново раньше сжиганий — выплаченное не долг.
        let (mut again, _) = book();
        again.block(&REGTEST, &me, &C, &pay).unwrap();
        again.burns(&C, &[b(0), b(1)], 100).unwrap();
        assert_eq!(again.debts.keys().collect::<Vec<_>>(), [&burn_key(&C, 1)]);
        // Чужой перевод с такой же запиской ничего не закрывает.
        let fake = block(6, again.last_hash.unwrap(), 0, vec![send(1, [4; 32], 1, 0, &burn_key(&C, 1))]);
        again.block(&REGTEST, &me, &C, &fake).unwrap();
        assert_eq!(again.debts.len(), 1);
    }

    #[test]
    fn light_blocks_do_not_confirm() {
        let t = |algos: &[u8]| -> Vec<Block> { algos.iter().enumerate().map(|(i, a)| block(100 - i as u64, [0; 32], *a, vec![])).collect() };
        assert_eq!(safe_height(&t(&[0, 1, 0, 1]), 3), Some(97));
        assert_eq!(safe_height(&t(&[2, 2, 2, 2, 2]), 3), None);
        assert_eq!(safe_height(&t(&[0, 2, 1, 2, 2, 0, 2]), 3), Some(94));
    }

    #[test]
    fn book_survives_disk() {
        let f = std::env::temp_dir().join(format!("cynix-bridge-test-{}.json", std::process::id()));
        let mut k = Book::open(f.clone(), "мост А", 5, 50).unwrap();
        k.burns(&C, &[Burn { id: 0, key: [4; 32], amount: u64::MAX }], 60).unwrap();
        k.payments.insert("x".into(), Payment { nonce: 7, tx: vec![1, 255] });
        k.paid.insert("refund:1".into());
        k.last_hash = Some([8; 32]);
        k.save().unwrap();
        assert_eq!(Book::open(f.clone(), "мост А", 0, 0).unwrap(), k);
        assert!(Book::open(f.clone(), "мост Б", 0, 0).is_err());
        std::fs::write(&f, "{").unwrap();
        assert!(Book::open(f.clone(), "мост А", 0, 0).is_err(), "испорченную книгу не начинать заново молча");
        let _ = std::fs::remove_file(f);
    }
}
