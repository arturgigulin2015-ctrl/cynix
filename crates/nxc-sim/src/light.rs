//! «Лёгкий блок перевода» (идея пользователя, TODO; J-061): отправитель сам находит блок
//! с маленькой работой BLAKE3 (~20 с на телефоне), без награды. Проверяем две атаки
//! на трёх вариантах правил. Модель — не код сети: правила ещё не приняты.
//!
//! Варианты:
//! - A «как обычный блок»: лёгкий блок весит в цепи как обычный (1 блок = 1 шаг).
//! - B «окончательный, вес — его работа»: ветки сравниваются по сумме работы лёгких блоков.
//! - C «вес 0»: лёгкий блок не участвует в выборе ветки; окончательно — после обычного блока.
//!
//! Атака 1 — подмена перевода: злоумышленник платит продавцу, продавец ждёт подтверждения,
//! злоумышленник тайно строит другую ветку, где эти деньги ушли ему же, и публикует её.
//! Атака 2 — спам: видеокарта делает лёгкие блоки без остановки — сколько места и трафика
//! уходит у всех узлов и сколько стоит злоумышленнику.

use nxc_consensus::Params;
use nxc_consensus::amount::format_atoms;

use crate::model::{Rng, SEED};

/// Хешрейт BLAKE3, хеш/с (допущения, порядок величины).
const PHONE: u128 = 2_000_000; // телефон, 1 ядро
const GPU: u128 = 5_000_000_000; // одна игровая видеокарта
/// Сложность лёгкого блока: телефон находит за ~20 с.
const LIGHT_D: u128 = PHONE * 20;
/// Размер минимального лёгкого блока: заголовок 221 + перевод ~140, байт.
const LIGHT_BYTES: u128 = 361;
/// Число узлов, каждый хранит и пересылает каждый блок.
const NODES: u128 = 1_000;

/// Миллисекунд до находки лёгкого блока при хешрейте `h` (случайно, экспонента по миллисекундам).
fn light_ms(rng: &mut Rng, h: u128) -> u128 {
    let per_ms = h / 1_000;
    if per_ms >= LIGHT_D {
        return 1;
    }
    let threshold = ((per_ms << 64) / LIGHT_D) as u64;
    let mut ms = 1;
    while rng.next() >= threshold {
        ms += 1;
    }
    ms
}

/// Вариант A и B: продавец ждёт `k` лёгких подтверждений. Злоумышленник с одной видеокартой
/// строит тайную ветку из `k + 1` лёгких блоков. Честные лёгкие блоки делают только
/// отправители (по одному на перевод, ~раз в 20 с при живой сети). Возвращает (доля успеха %, среднее время атаки, мс).
fn race_light(rng: &mut Rng, k: u64, trials: u64) -> (u64, u128) {
    let (mut wins, mut total_ms) = (0u64, 0u128);
    for _ in 0..trials {
        // Честная ветка растёт на 1 лёгкий блок за время телефона; злоумышленник — за время видеокарты.
        let (mut honest, mut attacker, mut t_h, mut t_a) = (k, 0u64, light_ms(rng, PHONE), light_ms(rng, GPU));
        let mut now = 0u128;
        while attacker <= honest && now < 3_600_000 {
            if t_a <= t_h {
                now = t_a;
                attacker += 1;
                t_a = now + light_ms(rng, GPU);
            } else {
                now = t_h;
                honest += 1;
                t_h = now + light_ms(rng, PHONE);
            }
        }
        if attacker > honest {
            wins += 1;
            total_ms += now;
        }
    }
    (wins * 100 / trials, total_ms / u128::from(wins.max(1)))
}

/// Вариант C до обычного блока: два лёгких блока-соперника (продавцу — перевод ему, остальным —
/// перевод себе). Ветки равны (вес 0), майнеры берут тот, что увидели первым. Злоумышленник
/// подключён напрямую к доле майнеров `direct` %: они видят его блок первым. Успех — следующий
/// обычный блок нашли на его стороне.
fn race_zero_weight(rng: &mut Rng, direct: u64, trials: u64) -> u64 {
    (0..trials).filter(|_| rng.chance(direct)).count() as u64 * 100 / trials
}

/// Вариант C после `z` обычных блоков сверху: как в Bitcoin — злоумышленник с долей `q` %
/// хешрейта майнеров догоняет честную цепь (формула Накамото, приближение испытаниями).
fn race_normal(rng: &mut Rng, q: u64, z: u64, trials: u64) -> u64 {
    let mut wins = 0;
    for _ in 0..trials {
        // Злоумышленник майнит свою ветку с самого начала, пока продавец ждёт `z` блоков.
        let (mut honest, mut attacker) = (0u64, 0u64);
        while honest < z {
            if rng.chance(q) {
                attacker += 1;
            } else {
                honest += 1;
            }
        }
        while attacker <= honest && honest < z + 60 {
            if rng.chance(q) {
                attacker += 1;
            } else {
                honest += 1;
            }
        }
        if attacker > honest {
            wins += 1;
        }
    }
    wins * 1_000 / trials // в промилле
}

pub fn run(p: &Params) {
    let mut rng = Rng(SEED);
    println!("Лёгкий блок перевода — две атаки (сеть {}). Допущения: телефон {} МХ/с BLAKE3,", p.name, PHONE / 1_000_000);
    println!("видеокарта злоумышленника {} ГХ/с; лёгкий блок — ~20 с на телефоне, {} мс на видеокарте.", GPU / 1_000_000_000, LIGHT_D * 1_000 / GPU);
    println!("Успех атаки — злоумышленник забрал деньги назад после того, как продавец счёл перевод подтверждённым.\n");

    println!("АТАКА 1 — подмена перевода (1000 попыток на строку)");
    println!("| Вариант правил | Продавец ждёт | Успех атаки | Время атаки |");
    println!("|---|---|---|---|");
    for k in [1u64, 10, 100] {
        let (w, ms) = race_light(&mut rng, k, 1_000);
        println!("| A и B: лёгкий блок окончательный | {k} лёгк. блоков (~{} с) | **{w}%** | {} мс |", k * 20, ms);
    }
    // Вариант A: лёгкий блок весит как обычный — переписывается и история обычных блоков.
    let hour = 3_600 / p.block_time_secs;
    let (w, ms) = race_light(&mut rng, hour, 300);
    println!("| A: + переписать час обычных блоков ({hour} шт.) | — | **{w}%** | {} мс |", ms);
    for direct in [10u64, 50, 90] {
        let w = race_zero_weight(&mut rng, direct, 10_000);
        println!("| C: вес 0, продавец верит лёгкому блоку | 0 обычных (майнеров у злоумышленника первым {direct}%) | **{w}%** | — |");
    }
    for z in [1u64, 3, 6] {
        let w = race_normal(&mut rng, 10, z, 20_000);
        println!("| C: вес 0, ждать обычные блоки | {z} обычн. (~{} мин), у злоумышленника 10% майнинга | **{}.{}%** | — |", z * 2, w / 10, w % 10);
    }

    println!("\nАТАКА 2 — спам лёгкими блоками одной видеокартой (сутки)");
    println!("| Ограничение | Лёгких блоков в сутки | Место у каждого узла | Трафик всей сети | Цена злоумышленнику (комиссии) |");
    println!("|---|---|---|---|---|");
    let day_ms: u128 = 86_400_000;
    let per_day_free = day_ms * GPU / 1_000 / LIGHT_D;
    let gap_min = 4u128; // лёгкий блок — только если обычного нет ≥ 4 мин; не больше одного на обычный
    let per_day_limited = 24 * 60 / gap_min;
    let fee = p.min_fee as u128;
    for (name, n) in [("нет", per_day_free), ("1 лёгкий на обычный и пауза ≥ 4 мин", per_day_limited)] {
        let bytes = n * LIGHT_BYTES;
        println!(
            "| {name} | {n} | {} КБ | {} МБ | {} NXC |",
            bytes / 1_000,
            bytes * NODES / 1_000_000,
            format_atoms(u64::try_from(n * fee).unwrap_or(u64::MAX))
        );
    }
    let full = per_day_limited * u128::from(p.max_block_bytes);
    println!("| то же, но злоумышленник набивает лёгкий блок до 1 МБ своими переводами | {per_day_limited} | {} МБ | {} ГБ | столько же, сколько обычные полные блоки |", full / 1_000_000, full * NODES / 1_000_000_000);

    spam_cost(p);
}

/// Черновик схемы (TODO, 16.12.2026): лёгкий блок не чаще раза в `GAP` с, до `PER_BLOCK`
/// переводов, перевод в нём платит двойную комиссию — половина сжигается. Плюс идея
/// пользователя: чем чаще счёт переводит, тем дороже — множитель ×2 за каждые `STEP`
/// переводов счёта за последний час. Сколько теряет спамер, забивающий все лёгкие блоки.
fn spam_cost(p: &Params) {
    const GAP: u128 = 30;
    const PER_BLOCK: u128 = 50;
    /// Доплата за срочность, сжигается: 0.01 NXC.
    const URGENT: u128 = 1_000_000;
    /// Байт лёгкого блока: заголовок + переводы по ~140 байт.
    const BLOCK_BYTES: u128 = 221 + PER_BLOCK * 140;
    const STEP: u128 = 10;
    let day = 86_400u128;
    let blocks = day / GAP;
    let txs = blocks * PER_BLOCK;
    let fee = u128::from(p.min_fee) + URGENT; // обычная + сжигаемая доплата
    let to_nxc = |a: u128| format_atoms(u64::try_from(a).unwrap_or(u64::MAX));
    println!("\nАТАКА 3 — спамер забивает ВСЕ лёгкие блоки своими переводами (черновик схемы: 1 лёгкий блок в {GAP} с, {PER_BLOCK} переводов, доплата 0.01 NXC сжигается)");
    println!("Переводов за сутки: {txs}; место у узла: {} МБ/сутки (хранится 60 суток — до {} ГБ).", blocks * BLOCK_BYTES / 1_000_000, blocks * BLOCK_BYTES * 60 / 1_000_000_000);
    println!("| Как спамит | Счетов | Комиссия за сутки | Из неё сожжено |");
    println!("|---|---|---|---|");
    // Без растущей комиссии: каждый перевод — по 2 минимальные.
    println!("| без растущей комиссии | любое | {} NXC | {} NXC |", to_nxc(txs * fee), to_nxc(txs * URGENT));
    // С растущей: за час счёт делает txs/24/accounts переводов; k-й перевод в часе стоит fee · 2^(k/STEP).
    for accounts in [1u128, 100, 10_000, 100_000] {
        // Переводов в час txs/24 поровну: `r` счетов делают q + 1, остальные q.
        let n = txs / 24;
        let (q, r) = (n / accounts, n % accounts);
        let cost_of = |count: u128| -> u128 {
            let mut c: u128 = 0;
            for k in 0..count {
                let mult = 1u128.checked_shl(u32::try_from(k / STEP).unwrap_or(127)).unwrap_or(u128::MAX);
                c = c.saturating_add(fee.saturating_mul(mult));
                if c > u128::from(u64::MAX) {
                    break;
                }
            }
            c
        };
        let hour_total = cost_of(q + 1).saturating_mul(r).saturating_add(cost_of(q).saturating_mul(accounts - r));
        // Завести счёт = перевести на него хотя бы минимум; комиссия за это — одна минимальная.
        let setup = accounts * u128::from(p.min_fee);
        let total = hour_total.saturating_mul(24).saturating_add(setup);
        let shown = if total >= u128::from(u64::MAX) { "больше всех монет сети".to_string() } else { format!("{} NXC", to_nxc(total)) };
        println!("| растущая комиссия, переводы поровну по счетам | {accounts} | {shown} | почти всё |");
    }
    println!("Честный человек: 1–5 переводов в час — множитель ×1, доплата за лёгкий блок {} NXC.", to_nxc(URGENT));

    // Хранение (идея пользователя): лёгкий блок старше `COMPACT` обычных блоков узел хранит
    // только хешем (32 байта); тела обычных блоков — 60 суток, как сейчас (J-052).
    const COMPACT: u128 = 10_000;
    let compact_days = COMPACT * u128::from(p.block_time_secs) / day;
    let keep_days = u128::from(p.history_keep_blocks) * u128::from(p.block_time_secs) / day;
    println!("\nХРАНЕНИЕ лёгких блоков у узла, если спамер забивает их всегда (в сутки {blocks} лёгких блоков по {} КБ)", BLOCK_BYTES / 1_000);
    println!("| Как хранить | Занято сейчас | Прибавка за год |");
    println!("|---|---|---|");
    let hashes_year = blocks * 365 * 32;
    println!("| целиком {keep_days} суток, потом хеш | {} МБ | {} МБ |", blocks * keep_days * BLOCK_BYTES / 1_000_000, hashes_year / 1_000_000);
    println!("| целиком {compact_days} суток (10 000 обычных блоков), потом хеш | **{} МБ** | {} МБ |", blocks * compact_days * BLOCK_BYTES / 1_000_000, hashes_year / 1_000_000);
    println!("Без спама (лёгкий блок только когда нет майнеров) — в сотни раз меньше.");
}
