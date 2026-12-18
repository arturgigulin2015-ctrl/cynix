//! Модель саморегулирующейся экономики (идея пользователя, TODO; J-070). Не правила сети.
//!
//! - **Комиссия за место в блоке**, не процент от суммы: базовая цена перевода меняется каждый
//!   блок по заполненности (как EIP-1559): заполнено больше половины — дороже, меньше — дешевле,
//!   не больше ±12.5% за блок, не ниже минимальной комиссии. Базовая часть сжигается.
//! - **Рейтинг отправителя 0…1**: новый счёт — 0.5; перевод реже раза в 10 мин — +0.05,
//!   чаще — −0.1. Надбавка к комиссии `(1 − рейтинг) · 50%`, тоже сжигается.
//! - Порядок в блоке — по чаевым майнеру (у всех одинаковые), а не по надбавке: спамер,
//!   который платит больше сжигания, не получает за это очереди.
//! - Награда — функции выпуска из `nxc-consensus` (от остатка до лимита).
//!
//! Спрос: честные переводы с готовностью платить от 0 до `WILL` (равномерно) — дорогая
//! комиссия отсекает часть; спрос каждый блок случайно колеблется ±50%. Спамер тратит до
//! `SPAM_BUDGET_DAY` в сутки.

use nxc_consensus::Params;
use nxc_consensus::amount::{COIN, format_atoms};
use nxc_consensus::emission::{block_reward, epoch_reward, is_reward_epoch_start};
use nxc_consensus::split::split_block_reward;

use crate::model::{Rng, SEED};

/// Переводов в полном блоке (1 МБ / ~140 байт).
const CAPACITY: u64 = 7_000;
/// Сколько честный человек готов заплатить за перевод максимум, атомы (0.01 NXC).
const WILL: u64 = COIN / 100;
/// Чаевые майнеру за перевод, атомы.
const TIP: u64 = COIN / 100_000;
/// Бюджет спамера в сутки, атомы (богатый злоумышленник).
const SPAM_BUDGET_DAY: u64 = 10_000 * COIN;
/// Сколько монет должно лежать в фонде (идея пользователя, J-071).
const FUND_TARGET: u64 = 1_000_000 * COIN;
/// Фонд тратит на развитие в сутки (допущение модели).
const FUND_SPEND_DAY: u64 = 500 * COIN;
/// Доля комиссии майнеру, %.
const FEE_MINER: u64 = 10;

/// Доля комиссии в фонд, ‰: фонд пуст — 500‰, ровно цель — 250‰, вдвое больше цели — 0.
/// Остаток (после майнера) сгорает: чем полнее фонд, тем больше сгорает.
fn fund_share(fund: u64) -> u64 {
    let f = u128::from(fund);
    let t = u128::from(FUND_TARGET);
    let v = if f < t { 250 + 250 * (t - f) / t } else { (250 * (2 * t).saturating_sub(f) / t).min(250) };
    v as u64
}

struct Scenario {
    name: &'static str,
    /// Честных переводов, которые хотят пройти в блоке.
    honest: u64,
    /// Средний рейтинг честных (постоянные — 0.9, новые — 0.5), в тысячных.
    honest_rating: u64,
    /// Переводов спамера в блоке и сколько у него счетов.
    spam: u64,
    spam_accounts: u64,
    /// Монет в обращении на старте.
    start_circ: u64,
    /// Монет в фонде на старте.
    start_fund: u64,
}

struct Result {
    fullness_pct: u64,
    honest_fee: u64,
    honest_passed_pct: u64,
    burned_day: u64,
    miner_block: u64,
    circ_end: u64,
    swing_pct: u64,
    spam_day: u64,
    fund_end: u64,
    fund_share_end: u64,
}

/// Рейтинг спамера в тысячных: каждый счёт делает `per_account_per_10min` переводов за 10 минут.
fn spam_rating(per_account_per_10min: u64) -> u64 {
    // Установившееся значение: если чаще раза в 10 мин — каждый перевод −0.1 → 0; реже — растёт к 1.
    if per_account_per_10min > 1 { 0 } else { 1_000 }
}

fn run_one(p: &Params, s: &Scenario, blocks: u64) -> Result {
    let mut circ = s.start_circ;
    let mut fund = s.start_fund;
    let spend_block = FUND_SPEND_DAY * p.block_time_secs / 86_400;
    let mut epoch = epoch_reward(p, circ);
    let mut base = p.min_fee;
    let (mut burned, mut miner_total, mut full_sum, mut honest_sent, mut honest_wanted, mut spam_paid) = (0u128, 0u128, 0u128, 0u128, 0u128, 0u128);
    let (mut lo, mut hi) = (u64::MAX, 0u64);
    let blocks_per_10min = 600 / p.block_time_secs;
    let spam_r = (s.spam * blocks_per_10min).checked_div(s.spam_accounts).map_or(1_000, spam_rating);
    let budget_block = u128::from(SPAM_BUDGET_DAY) * u128::from(p.block_time_secs) / 86_400;
    let mut rng = Rng(SEED);
    // Дробные остатки переводов (в тысячных), чтобы малый спрос не терялся при округлении.
    let mut carry: u64 = 0;
    let surcharge = |r: u64| (1_000 - r.min(1_000)) * 500 / 1_000; // тысячные доли: до 50%
    for h in 1..=blocks {
        let honest_fee = base + base * surcharge(s.honest_rating) / 1_000 + TIP;
        // Готовых платить столько: равномерно от 0 до WILL.
        let noise = 500 + rng.next() % 1_001; // 50%…150%, тысячные
        let want_milli = s.honest * noise * WILL.saturating_sub(honest_fee) / WILL + carry;
        let willing = want_milli / 1_000;
        carry = want_milli % 1_000;
        let spam_fee_now = base + base * surcharge(spam_r) / 1_000 + TIP;
        let spam_want = u64::try_from((budget_block / u128::from(spam_fee_now)).min(u128::from(s.spam))).unwrap_or(0);
        let total = willing + spam_want;
        // Места делятся поровну по чаевым: при нехватке каждый проходит с одной вероятностью.
        let (inc_h, inc_s) = if total <= CAPACITY { (willing, spam_want) } else { (willing * CAPACITY / total, spam_want * CAPACITY / total) };
        let spam_fee = spam_fee_now;
        // Комиссии блока (без чаевых): майнеру 10%, в фонд — по его наполненности, остальное сгорает.
        let fees = u128::from(inc_h) * u128::from(honest_fee - TIP) + u128::from(inc_s) * u128::from(spam_fee - TIP);
        let tips = u128::from(inc_h + inc_s) * u128::from(TIP);
        let to_miner = fees * u128::from(FEE_MINER) / 100;
        let to_fund = fees * u128::from(fund_share(fund)) / 1_000;
        let burn = fees - to_miner - to_fund;
        if is_reward_epoch_start(p, h) {
            epoch = epoch_reward(p, circ);
        }
        // Награда блока не сгорает: майнеру, узлам и фонду — как сейчас в правилах (split).
        let reward = block_reward(p, epoch, circ);
        let r = split_block_reward(p, reward);
        // Доля фонда из награды — тоже по наполненности: выше цели уменьшается до 0, невыплаченное не выпускается.
        let reward_fund = u128::from(r.fund) * u128::from(fund_share(fund).min(250)) / 250;
        let minted = u128::from(r.minted()) - u128::from(r.fund) + reward_fund;
        fund = (u128::from(fund) + reward_fund + to_fund).saturating_sub(u128::from(spend_block)) as u64;
        circ = (u128::from(circ) + minted).saturating_sub(burn).min(u128::from(p.supply_cap)) as u64;
        burned += burn;
        miner_total += u128::from(r.miner) + to_miner + tips;
        let used = inc_h + inc_s;
        full_sum += u128::from(used);
        honest_sent += u128::from(inc_h);
        honest_wanted += u128::from(s.honest * noise / 1_000);
        spam_paid += u128::from(inc_s) * u128::from(spam_fee);
        // Новая базовая цена: ±12.5% максимум, к заполненности 50%.
        let half = CAPACITY / 2;
        base = if used >= half { base + base * (used - half) / half / 8 } else { base - base * (half - used) / half / 8 }.max(p.min_fee);
        if h > blocks - 1_000 {
            lo = lo.min(base);
            hi = hi.max(base);
        }
    }
    let days = u128::from(blocks * p.block_time_secs / 86_400).max(1);
    let fee_now = base + base * surcharge(s.honest_rating) / 1_000 + TIP;
    Result {
        fullness_pct: (full_sum * 100 / (u128::from(blocks) * u128::from(CAPACITY))) as u64,
        honest_fee: fee_now,
        honest_passed_pct: (honest_sent * 100).checked_div(honest_wanted).map_or(100, |v| v.min(100) as u64),
        burned_day: (burned / days) as u64,
        miner_block: (miner_total / u128::from(blocks)) as u64,
        circ_end: circ,
        swing_pct: ((hi - lo) * 100).checked_div(lo).unwrap_or(0),
        spam_day: (spam_paid / days) as u64,
        fund_end: fund,
        fund_share_end: fund_share(fund),
    }
}

pub fn run(p: &Params) {
    let year = 365 * 86_400 / p.block_time_secs;
    let m = 1_000_000 * COIN;
    let scenarios = [
        Scenario { name: "Пустая сеть (2 перевода в блоке)", honest: 2, honest_rating: 900, spam: 0, spam_accounts: 0, start_circ: 5 * m, start_fund: 0 },
        Scenario { name: "Обычная (300 в блоке)", honest: 300, honest_rating: 900, spam: 0, spam_accounts: 0, start_circ: 5 * m, start_fund: 0 },
        Scenario { name: "Обычная, все новые пользователи (рейтинг 0.5)", honest: 300, honest_rating: 500, spam: 0, spam_accounts: 0, start_circ: 5 * m, start_fund: 0 },
        Scenario { name: "Перегрузка (хотят 20 000 в блоке)", honest: 20_000, honest_rating: 900, spam: 0, spam_accounts: 0, start_circ: 5 * m, start_fund: 0 },
        Scenario { name: "Спамер, 1 счёт, 6 000 в блоке", honest: 300, honest_rating: 900, spam: 6_000, spam_accounts: 1, start_circ: 5 * m, start_fund: 0 },
        Scenario { name: "Спамер, 100 000 новых счетов", honest: 300, honest_rating: 900, spam: 6_000, spam_accounts: 100_000, start_circ: 5 * m, start_fund: 0 },
        Scenario { name: "Почти у лимита (49.9 млн), обычная", honest: 300, honest_rating: 900, spam: 0, spam_accounts: 0, start_circ: 49_900_000 * COIN, start_fund: m },
        Scenario { name: "Фонд переполнен (3 млн), перегрузка", honest: 20_000, honest_rating: 900, spam: 0, spam_accounts: 0, start_circ: 5 * m, start_fund: 3 * m },
    ];
    println!("Модель экономики (сеть {}): комиссия за место с ценой, меняющейся каждый блок; рейтинг 0…1, новый — 0.5;", p.name);
    println!("надбавка (1 − рейтинг)·50%; комиссия: майнеру 10%, в фонд 0…50% (цель фонда 1 млн, фонд тратит 500 NXC/сутки), остальное сгорает;");
    println!("награда блока не сгорает (майнер / узлы / фонд — как в правилах). Год = {year} блоков.");
    println!("Для сравнения сейчас: перевод 40 NXC стоит 0.1 NXC (0.25% от суммы); перевод 1 NXC — 0.0025.\n");
    println!("| Сценарий | Заполнение блоков | Комиссия честного перевода в конце | Честных прошло | Сгорает в сутки | Майнеру за блок (награда + доля комиссии) | Монет через год | Скачки цены места (последние 1000 блоков) | Спамер платит в сутки | Фонд через год | Доля комиссии в фонд в конце |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
    for s in &scenarios {
        let r = run_one(p, s, year);
        println!(
            "| {} | {}% | {} NXC | {}% | {} NXC | {} NXC | {} | {}% | {} | {} | {}% |",
            s.name,
            r.fullness_pct,
            format_atoms(r.honest_fee),
            r.honest_passed_pct,
            format_atoms(r.burned_day),
            format_atoms(r.miner_block),
            format_atoms(r.circ_end / COIN * COIN),
            r.swing_pct,
            if s.spam == 0 { "—".to_string() } else { format!("{} NXC", format_atoms(r.spam_day)) },
            format_atoms(r.fund_end / COIN * COIN),
            r.fund_share_end / 10
        );
    }
}
