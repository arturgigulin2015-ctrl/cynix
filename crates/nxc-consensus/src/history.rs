//! Сколько истории хранит полный узел (SPEC 4.3, 6; J-030).
//!
//! Полный узел хранит все заголовки, текущее состояние и тела только последних
//! `history_keep_blocks` блоков. Новый узел синхронизируется по заголовкам и снимку
//! состояния (snap-sync, SPEC 7.2), старые тела ему не нужны. Поэтому место на диске
//! не растёт с годами: при полных блоках ~43 ГБ тел + ~0.6 ГБ заголовков за 10 лет + состояние.
//! Архивный узел (обозреватель блоков) может хранить всё, но выплат за это не получает.

use crate::params::Params;

/// Хранит ли полный узел тело блока `height`, когда вершина цепи — `tip`.
pub const fn keeps_body(p: &Params, tip: u64, height: u64) -> bool {
    height + p.history_keep_blocks > tip
}

/// Сколько последних блоков полный узел держит целиком (J-052): окно хранения тел, но не
/// меньше, чем нужно для сложности (4 окна LWMA на оба алгоритма), медианы времени и реорганизации.
pub const fn kept_blocks(p: &Params) -> u64 {
    let need = 4 * p.lwma_window + p.mtp_window + p.max_reorg_depth + 1;
    if p.history_keep_blocks > need { p.history_keep_blocks } else { need }
}

/// Высоты, из которых берётся вызов проверки хранения в эпохе узлов, начинающейся на
/// `epoch_start` (SPEC 4.3): только хранимые тела — с запасом на всю эпоху — и не
/// ближе `max_reorg_depth` к началу эпохи, не genesis. `None` — истории ещё мало.
pub const fn proof_heights(p: &Params, epoch_start: u64) -> Option<(u64, u64)> {
    let Some(hi) = epoch_start.checked_sub(p.max_reorg_depth) else { return None };
    // Не genesis: в нём нет транзакций, ответить было бы нечем (J-044).
    let lo = match (epoch_start + p.node_epoch).saturating_sub(p.history_keep_blocks) {
        0 => 1,
        x => x,
    };
    if lo > hi { None } else { Some((lo, hi)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::MAINNET;

    #[test]
    fn keeps_last_window_only() {
        let k = MAINNET.history_keep_blocks;
        assert!(keeps_body(&MAINNET, 1_000_000, 1_000_000));
        assert!(keeps_body(&MAINNET, 1_000_000, 1_000_000 - k + 1));
        assert!(!keeps_body(&MAINNET, 1_000_000, 1_000_000 - k));
        assert!(keeps_body(&MAINNET, 10, 0), "молодая цепь хранится целиком");
    }

    #[test]
    fn proofs_ask_only_kept_blocks() {
        assert_eq!(proof_heights(&MAINNET, 50), None);
        assert_eq!(proof_heights(&MAINNET, 720), Some((1, 620)));
        let start = 10_000_000;
        let (lo, hi) = proof_heights(&MAINNET, start).expect("истории хватает");
        assert_eq!(hi, start - 100);
        // Узел отвечает до конца эпохи: вызов всё ещё в хранимом окне.
        assert!(keeps_body(&MAINNET, start + MAINNET.node_epoch - 1, lo));
        assert!(hi - lo > 40_000, "вызов из ~59 суток истории");
    }
}
