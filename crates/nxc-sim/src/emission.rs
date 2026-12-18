//! Прогон эмиссии без комиссий: блок за блоком по правилам SPEC 3.5 и 4.1.
//! Печатает таблицу по годам и вехи, рядом — что обещает SPEC.

use nxc_consensus::bond::node_bond;
use nxc_consensus::emission::{block_reward, epoch_reward, is_reward_epoch_start};
use nxc_consensus::split::split_block_reward;
use nxc_consensus::{Params, format_atoms};

#[derive(Default)]
struct Totals {
    miner: u64,
    node_pool: u64,
    fund: u64,
    unminted: u64,
}

pub fn run(p: &Params) {
    let year = p.blocks_per_year();
    let max_height = 40 * year;

    let mut circ: u64 = 0;
    let mut epoch = 0;
    let mut totals = Totals::default();
    let mut half_at = None;
    let mut tail_at = None;
    let mut cap_at = None;

    println!("Сеть: {}  (блоков в году: {year})", p.name);
    println!("{:>4} {:>10} {:>24} {:>14} {:>14}", "год", "высота", "в обращении, NXC", "награда", "залог узла");

    for h in 0..max_height {
        if is_reward_epoch_start(p, h) {
            epoch = epoch_reward(p, circ);
            if tail_at.is_none() && epoch == p.tail_reward {
                tail_at = Some(h);
            }
        }
        let reward = block_reward(p, epoch, circ);
        if h % year == 0 {
            println!(
                "{:>4} {:>10} {:>24} {:>14} {:>14}",
                h / year,
                h,
                format_atoms(circ),
                format_atoms(reward),
                format_atoms(node_bond(p, reward)),
            );
        }
        let s = split_block_reward(p, reward);
        circ += s.minted();
        totals.miner += s.miner;
        totals.node_pool += s.node_pool;
        totals.fund += s.fund;
        totals.unminted += s.unminted;

        if half_at.is_none() && circ >= p.supply_cap / 2 {
            half_at = Some(h);
        }
        if circ >= p.supply_cap {
            cap_at = Some(h);
            break;
        }
    }

    let fmt_h = |h: Option<u64>| match h {
        // Десятые доли года — целочисленно: h × 10 / year.
        Some(h) => format!("блок {h:>10}  ≈ {}.{} г.", h / year, h * 10 / year % 10),
        None => format!("не достигнуто за {} лет", max_height / year),
    };
    println!();
    println!("Вехи                       модель                        SPEC 3.5");
    println!("Половина лимита            {}   ≈ 722 000 блоков, 2.7 г.", fmt_h(half_at));
    println!("Награда дошла до хвоста    {}   ≈ 6 420 000 блоков, 24.4 г.", fmt_h(tail_at));
    println!("Лимит 50 млн достигнут     {}   ≈ 7 570 000 блоков, 28.7 г.", fmt_h(cap_at));
    println!();
    println!("Итого выплачено (без комиссий):");
    println!("  майнерам          {:>24}", format_atoms(totals.miner));
    println!("  пул узлов         {:>24}", format_atoms(totals.node_pool));
    println!("  фонд              {:>24}", format_atoms(totals.fund));
    println!("  не выпущено       {:>24}", format_atoms(totals.unminted));
    println!("  в обращении       {:>24}", format_atoms(circ));
    assert_eq!(totals.miner + totals.node_pool + totals.fund, circ, "сумма выплат ≠ supply");
    assert!(circ <= p.supply_cap, "превышен лимит эмиссии");
}
