# Где искать действующее правило
Только ссылки на источник, без истории обсуждений (история — в [JOURNAL](JOURNAL.md)).

| Область | Источник |
|---|---|
| Как должна работать сеть | [SPEC](spec/SPEC.md) |
| Числа сети | `crates/nxc-consensus/src/params.rs`, [SPEC 1, 3.5, 4, 12.6](spec/SPEC.md) |
| Эмиссия, ограничение лимитом на каждом блоке | [SPEC 3.5](spec/SPEC.md), `emission.rs`, [J-003](JOURNAL.md) |
| Доли и остаток округления | [SPEC 4.1](spec/SPEC.md), `split.rs`, [J-001, J-018](JOURNAL.md) |
| Комиссия, фонд, жизнь у лимита | [SPEC 2.4, 3.5, 4.1](spec/SPEC.md), `fee.rs`, [J-018](JOURNAL.md) |
| Залог узла | [SPEC 4.2](spec/SPEC.md), `bond.rs` |
| Сложность LWMA, время решения, поправка 99/100 | [SPEC 3.3](spec/SPEC.md), `lwma.rs`, [J-005…J-008](JOURNAL.md) |
| Назначенный алгоритм (по высоте) и запасной выход | [SPEC 2.1, 3.2](spec/SPEC.md), `algo.rs`, [J-011…J-013, J-016](JOURNAL.md) |
| Вес цепи | [SPEC 3.1](spec/SPEC.md), `chainwork.rs`, [J-014…J-017](JOURNAL.md) |
| Временные метки, MTP и FTL | [SPEC 3.4](spec/SPEC.md), `timestamp.rs`, [J-009…J-011](JOURNAL.md) |
| Голосование майнеров | [SPEC 12](spec/SPEC.md), `versionbits.rs`, [J-002](JOURNAL.md) |
| Владельцы и зависимости крейтов | [ARCHITECTURE](ARCHITECTURE.md) |
| Правила кода, тестов и документации | [CONVENTIONS](CONVENTIONS.md) |
| Администраторов и особых ключей нет | [SPEC 0, 4](spec/SPEC.md) |
