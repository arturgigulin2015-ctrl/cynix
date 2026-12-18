//! Монеты в обращении на десятилетия вперёд: что будет у лимита 50 млн (SPEC 2.4, 3.5, 4.1, J-018).
//!
//! Каждый блок: награда по кривой эмиссии (но не больше места до лимита), комиссия
//! с объёма переводов блока по правилу `fee::required_fee`, распределение по
//! `split_block_reward` и `fee::split_fees`. Сожжённое уменьшает число монет и
//! освобождает место для следующих наград.
//!
//! Объём переводов — модель «оборота»: каждая монета в обращении за год меняет
//! владельца N раз, то есть в блоке переводится `circulating · N / блоков_в_году`.
//! Фонд в модели ничего не тратит (его монеты всё равно в обращении); отдельно
//! показано, какую долю всех монет он получает за год.

use nxc_consensus::emission::{block_reward, ceiling_fund_payment, epoch_reward, is_reward_epoch_start};
use nxc_consensus::fee::{required_fee, split_fees};
use nxc_consensus::split::split_block_reward;
use nxc_consensus::{COIN, Params};

const YEARS: u64 = 60;
const REPORT_EVERY: u64 = 5;

struct Scenario {
    name: &'static str,
    /// Оборот: сколько раз за год каждая монета меняет владельца, по номеру года.
    turnover: fn(u64) -> u64,
}

const SCENARIOS: [Scenario; 5] = [
    Scenario { name: "почти мёртвая сеть — оборот 0 (переводов нет, проверка выхода за лимит, J-073)", turnover: |_| 0 },
    Scenario { name: "тихо — каждая монета переходит из рук в руки 2 раза в год", turnover: |_| 2 },
    Scenario { name: "средне — 10 раз в год", turnover: |_| 10 },
    Scenario { name: "много — 50 раз в год", turnover: |_| 50 },
    Scenario {
        name: "волны — 2 года по 3 раза в год, 2 года по 30 раз",
        turnover: |y| if (y / 2).is_multiple_of(2) { 3 } else { 30 },
    },
];

#[derive(Default, Clone, Copy)]
struct Year {
    minted: u64,
    burned: u64,
    miner: u64,
    fund: u64,
    nodes: u64,
}

pub fn run(p: &Params) {
    println!(
        "Сеть: {}. Лимит — монеты в обращении. Комиссия {}–{}% от суммы перевода, рост с {} млн.",
        p.name,
        pct2(p.fee_rate_low_bps),
        pct2(p.fee_rate_high_bps),
        p.supply_cap / COIN * p.fee_knee_bps / 10_000 / 1_000_000
    );
    println!("«Майнеру/блок» — награда + доля комиссий, среднее за год. «Фонду, %/г» — сколько всех монет фонд получил за год.");
    for sc in &SCENARIOS {
        println!();
        println!("== {} ==", sc.name);
        println!(
            "{:>4} {:>13} {:>9} {:>13} {:>13} {:>12} {:>13} {:>13} {:>10}",
            "год", "в обращ., млн", "комиссия", "выпуск/год", "сожжено/год", "майнеру/блок", "узлам/год", "фонду/год", "фонду, %/г"
        );
        simulate(p, sc);
    }
}

fn simulate(p: &Params, sc: &Scenario) {
    let year_blocks = p.blocks_per_year();
    let (mut circ, mut fund_balance, mut epoch) = (0u64, 0u64, 0u64);
    let mut year = Year::default();
    let mut cap_year = None;
    let mut max_over = 0u64;
    let (mut low, mut high) = (u64::MAX, 0u64); // в обращении после 30-го года

    for h in 0..YEARS * year_blocks {
        let y = h / year_blocks;
        if is_reward_epoch_start(p, h) {
            epoch = epoch_reward(p, circ);
        }
        let reward = block_reward(p, epoch, circ);
        let r = split_block_reward(p, reward);
        let volume = (u128::from(circ) * u128::from((sc.turnover)(y)) / u128::from(year_blocks)) as u64;
        let fees = required_fee(p, volume, 159, circ);
        let f = split_fees(p, fees, circ);

        // У потолка майнеру платит фонд (J-075), монет не прибавляется.
        let from_fund = ceiling_fund_payment(p, circ, fund_balance);
        circ = (circ + r.minted()).checked_sub(f.burned).expect("сожгли больше, чем есть");
        fund_balance = fund_balance + r.fund + f.fund - from_fund;
        year.miner += from_fund;
        year.minted += r.minted();
        year.burned += f.burned;
        year.miner += r.miner + f.miner;
        year.fund += r.fund + f.fund;
        year.nodes += r.node_pool;
        // За лимит монеты выходят только на хвостовую награду (J-073) — следим, насколько.
        max_over = max_over.max(circ.saturating_sub(p.supply_cap));
        if cap_year.is_none() && circ + p.supply_cap / 1_000 >= p.supply_cap {
            cap_year = Some(y);
        }
        if y >= 30 {
            low = low.min(circ);
            high = high.max(circ);
        }

        if (h + 1) % year_blocks == 0 {
            let done = y + 1;
            if done.is_multiple_of(REPORT_EVERY) || done == 1 {
                let rate_ppm = required_fee(p, 1_000_000 * COIN, 159, circ) / COIN; // комиссия на 1 млн NXC
                println!(
                    "{:>4} {:>13} {:>8}% {:>13} {:>13} {:>12} {:>13} {:>13} {:>9}%",
                    done,
                    mln(circ),
                    ppm_pct(rate_ppm),
                    whole(year.minted),
                    whole(year.burned),
                    nxc2(year.miner / year_blocks),
                    whole(year.nodes),
                    whole(year.fund),
                    share(year.fund, circ)
                );
            }
            year = Year::default();
        }
    }
    println!(
        "Фонд за {YEARS} лет получил {} NXC — {}% монет в обращении (если ничего не тратил).",
        whole(fund_balance),
        share(fund_balance, circ)
    );
    if max_over > 0 {
        println!("Монеты выходили за лимит максимум на {} NXC (хвостовая награда; за лимитом сжигание растёт).", whole(max_over));
    } else {
        println!("За лимит монеты не выходили.");
    }
    match cap_year {
        Some(y) => println!("До 99.9% лимита дошли на {y}-м году."),
        None => println!("До 99.9% лимита не дошли за {YEARS} лет."),
    }
    if high > 0 {
        println!("После 30-го года в обращении от {} до {} млн.", mln(low), mln(high));
    }
}

fn pct2(bps: u64) -> String {
    format!("{}.{:02}", bps / 100, bps % 100)
}

fn ppm_pct(ppm: u64) -> String {
    format!("{}.{:03}", ppm / 10_000, ppm % 10_000 / 10)
}

fn mln(atoms: u64) -> String {
    let thousands = atoms / COIN / 1_000; // тыс. NXC
    format!("{}.{:03}", thousands / 1_000, thousands % 1_000)
}

fn whole(atoms: u64) -> String {
    nxc_consensus::format_atoms(atoms / COIN * COIN).trim_end_matches("00000000").trim_end_matches('.').to_string()
}

fn nxc2(atoms: u64) -> String {
    let cents = atoms / (COIN / 100);
    format!("{}.{:02}", cents / 100, cents % 100)
}

fn share(part: u64, total: u64) -> String {
    let permille = (u128::from(part) * 1000).checked_div(u128::from(total)).unwrap_or(0);
    format!("{}.{}", permille / 10, permille % 10)
}
