//! Рост состояния и истории (TEST_PLAN, этап 2, п. 2).
//!
//! 1. Замер на настоящем `nxc_state::State`: сколько времени занимает `state_root`
//!    с нуля и после блока, который меняет 12 000 счетов (6 000 переводов).
//! 2. Прогноз на годы: сколько места займут счета (состояние), история блоков у
//!    обычного полного узла (тела последних `history_keep_blocks`, J-030) и у архива,
//!    одни заголовки (лёгкий узел, телефон).

use std::time::Instant;

use nxc_chain::block::HEADER_BYTES;
use nxc_consensus::Params;
use nxc_crypto::hash;
use nxc_state::{Account, State};

/// Счетов в замере.
const MEASURE: [u64; 2] = [100_000, 1_000_000];
/// Счетов меняет один полный блок: отправитель и получатель у ~6 000 переводов.
const TOUCHED: u64 = 12_000;
/// Байт на счёт в базе: адрес 32 + ключ 32 + баланс 8 + nonce 8 + хеш листа 32,
/// и примерно вдвое больше на индексы базы.
const BYTES_PER_ACCOUNT: u64 = 2 * (32 + 32 + 8 + 8 + 32);
/// Новых счетов в сутки.
const NEW_PER_DAY: [u64; 4] = [100, 1_000, 10_000, 100_000];
/// Заполненность блоков, %.
const FILL: [u64; 3] = [10, 50, 100];
const YEARS: [u64; 3] = [1, 5, 10];

pub fn run(p: &Params) {
    println!("Сеть: {}. Состояние — сжатое дерево Меркла, корзины по 12 бит (SPEC 2.3).", p.name);
    println!("Время — на этом компьютере (сборка release). Слабое устройство (телефон, armv7) — примерно в 10 раз медленнее.");
    println!();
    println!("{:>12} {:>16} {:>22} {:>18}", "счетов", "заполнить, мс", "state_root с нуля, мс", "после блока, мс");
    let mut block_ms_1m = 0;
    for n in MEASURE {
        let mut s = State::new();
        let t = Instant::now();
        for i in 0..n {
            s.set_account(hash(&i.to_le_bytes()), Account { balance: i + 1, nonce: 0 });
        }
        let fill = t.elapsed().as_millis();
        let t = Instant::now();
        s.root();
        let full = t.elapsed().as_millis();
        let t = Instant::now();
        for i in 0..TOUCHED {
            let addr = hash(&(i * 7_919 % n).to_le_bytes());
            let a = s.account(&addr);
            s.set_account(addr, Account { balance: a.balance + 1, nonce: a.nonce + 1 });
        }
        s.root();
        let block = t.elapsed().as_millis();
        block_ms_1m = block;
        println!("{n:>12} {fill:>16} {full:>22} {block:>18}");
    }

    let year_blocks = p.blocks_per_year();
    println!();
    println!("Место на диске через годы (ГБ). Состояние — только счета; история — все блоки целиком.");
    println!("{:>16} {:>10} {:>14}", "новых счетов/сут", "лет", "состояние, ГБ");
    for per_day in NEW_PER_DAY {
        for y in YEARS {
            let accounts = per_day * 365 * y;
            println!("{per_day:>16} {y:>10} {:>14}", gb(accounts * BYTES_PER_ACCOUNT));
        }
    }
    println!();
    println!("{:>18} {:>10} {:>22} {:>22}", "заполнение блоков", "лет", "история (полный узел)", "заголовки (телефон)");
    for fill in FILL {
        for y in YEARS {
            let blocks = year_blocks * y;
            println!(
                "{:>17}% {y:>10} {:>19} ГБ {:>19} ГБ",
                fill,
                gb(blocks * p.max_block_bytes * fill / 100),
                gb(blocks * HEADER_BYTES as u64)
            );
        }
    }

    // Полный узел с обрезкой: заголовки + тела окна + состояние (10 тыс. новых счетов в сутки).
    println!();
    println!(
        "Полный узел хранит тела последних {} блоков (~{} сут.) + все заголовки + состояние (10 тыс. новых счетов в сутки).",
        p.history_keep_blocks,
        p.history_keep_blocks * p.block_time_secs / 86_400
    );
    println!("{:>18} {:>10} {:>18} {:>14}", "заполнение блоков", "лет", "полный узел, ГБ", "архив, ГБ");
    let node_disk = |fill: u64, y: u64| -> (u64, u64) {
        let blocks = year_blocks * y;
        let headers = blocks * HEADER_BYTES as u64;
        let state = 10_000 * 365 * y * BYTES_PER_ACCOUNT;
        let bodies = blocks.min(p.history_keep_blocks) * p.max_block_bytes * fill / 100;
        (headers + state + bodies, headers + state + blocks * p.max_block_bytes * fill / 100)
    };
    for fill in FILL {
        for y in YEARS {
            let (node, archive) = node_disk(fill, y);
            println!("{fill:>17}% {y:>10} {:>18} {:>14}", gb(node), gb(archive));
        }
    }
    let (node10, archive10) = node_disk(100, 10);

    let full_year = year_blocks * p.max_block_bytes;
    println!();
    println!("ИТОГ: после полного блока state_root при 1 млн счетов пересчитывается за {block_ms_1m} мс (на телефоне ~{} мс).", block_ms_1m * 10);
    println!(
        "ИТОГ: за 10 лет при полных блоках полный узел занимает {} ГБ (цель < 200), архив — {} ГБ ({} ГБ в год).",
        gb(node10),
        gb(archive10),
        full_year / 1_000_000_000
    );
    println!(
        "ИТОГ: заголовки для телефона — {} МБ в год; 10 тыс. новых счетов в сутки дают {} ГБ состояния за 10 лет.",
        year_blocks * HEADER_BYTES as u64 / 1_000_000,
        gb(10_000 * 3_650 * BYTES_PER_ACCOUNT)
    );
}

/// Гигабайты с одним знаком.
fn gb(bytes: u64) -> String {
    let tenth = bytes / 100_000_000;
    format!("{}.{}", tenth / 10, tenth % 10)
}
