# Модуль consensus
Крейт `crates/nxc-consensus`. Чистые функции правил сети, без ввода-вывода. Владельцы — в [ARCHITECTURE](../ARCHITECTURE.md#владельцы-правил).

## Файлы
| Файл | Что делает | SPEC |
|---|---|---|
| `src/lib.rs` | Список модулей, реэкспорт `COIN`, `format_atoms`, `Params` | — |
| `src/params.rs` | `Params` и `MAINNET` / `TESTNET` / `REGTEST` | 1, 3.5, 4, 12.6 |
| `src/algo.rs` | `Algo`, `Algo::assigned(height)` (по очереди: чётная — RandomX, J-016), `check_algo`, `lwma_solvetime` (смесь от родителя и от блока на 2 назад, J-017), `lwma_solvetime` — назначенный алгоритм и запасной выход через 20 мин | 2.1, 3.2 |
| `src/amount.rs` | `COIN`, `format_atoms` — 8 знаков, пробел между тысячами | 1 |
| `src/emission.rs` | `epoch_reward` (на первом блоке эпохи), `block_reward` (ограничение остатком на каждом блоке), `is_reward_epoch_start` | 3.5 |
| `src/split.rs` | `split_block_reward`: майнер 79 / узлы 12 / фонд 5 / не выпускается 4; остаток округления — майнеру. `node_epoch_payout`: пул узлов поровну, остаток и пул без узлов — в следующую эпоху | 4.1, 4.3 |
| `src/fee.rs` | `required_fee` (процент от суммы, 0.25% → 1% у лимита; минимум 0.0001 за каждые 160 байт — `min_fee_for_size`, J-029), `split_fees` (фонд 80% → 50%, майнер 10%, остальное сжигается) | 2.4, 4.1 |
| `src/chainwork.rs` | `block_weight = isqrt(D_rx · D_kp)` (256-битное произведение парой `u128`), `isqrt_product`, `add_weight` | 3.1 |
| `src/history.rs` | `keeps_body`, `proof_heights`: полный узел хранит тела последних 43 200 блоков, вызов проверки хранения — только из них (J-030) | 4.3, 6 |
| `src/bond.rs` | `node_bond = max(100 × reward, MIN_BOND)`, множитель — `bond_reward_multiple` (J-025) | 4.2 |
| `src/lwma.rs` | `LwmaSample`, `next_difficulty` — сложность LWMA отдельно для каждого алгоритма, `D` в `u128`; `window_for` — окно по среднему времени последних 10 блоков: медленно — 30 / 15, резкий рост — 45, иначе 60 (J-020…J-022) | 3.3 |
| `src/timestamp.rs` | `median_time_past`, `check_timestamp`, `TimestampError` — метка > родителя и > MTP (консенсус), FTL 120 (приём, по часам узла) | 3.4 |
| `src/versionbits.rs` | `signals`, `version_with_votes`, `state_at_window` — состояния DEFINED → STARTED → LOCKED_IN → ACTIVE / FAILED | 12 |

## Инварианты (проверяются тестами)
- Сумма частей распределения всегда равна входу.
- Награда блока никогда не превышает остаток до лимита (регрессия J-003).
- Порог голосования включительный; порог важнее таймаута в одном окне (J-002).
- `ACTIVE` и `FAILED` окончательны.
- Метка строго больше родителя и MTP; FTL включительный (J-010).
- Чужой алгоритм — только при `elapsed ≥ fallback_after`; запасной блок идёт в LWMA с вычетом порога, минимум 1 с (J-011). Обычный блок — смесь от родителя и половины от блока на 2 назад; ложь на границе переносит в другой алгоритм только долю `w` (J-017).
- Вес блока — корень вниз из произведения, симметричен, без переполнения до `D = 2^128 − 1` (J-014).
- LWMA: при идеальных временах сложность × 99/100; время решения ограничено ±6T; рост не больше ×10 за шаг; `1 ≤ D ≤ 2^96`, без переполнения (J-006, J-007).

## Как пользоваться
```rust
use nxc_consensus::{emission, split, params::MAINNET};
let er = emission::epoch_reward(&MAINNET, circulating_at_epoch_start);
let reward = emission::block_reward(&MAINNET, er, circulating_now);
let parts = split::split_block_reward(&MAINNET, height, reward);
```

## Чего здесь нет (пока)
Перевод `D` ↔ 256-битный target, NFT-триггеры, проверка хранения узлов — см. [TODO](../TODO.md).
