# Cynix — вход в контекст
Rust workspace, edition 2024. Внешние библиотеки — только в ядрах криптографии, майнинга, кошелька и майнера (см. ARCHITECTURE). Все правила SPEC работают в настоящей цепи; есть узел, кошелёк, майнер и мост для видеокарт — [CURRENT_STATE](CURRENT_STATE.md). Что осталось — [TODO](TODO.md), до запуска основной сети — [LAUNCH](LAUNCH.md). Следующий этап — приложение: [APP](APP.md).

## Порядок загрузки
1. Этот файл и [ARCHITECTURE](ARCHITECTURE.md) уже подключены через CLAUDE.md — не перечитывать.
2. Восстановить маршрут из [tasks/active_task.md](tasks/active_task.md): какая задача идёт и где остановились.
3. Выбрать **один** модуль в [MODULES](MODULES.md) и прочитать его документ.
4. Если задача меняет поведение сети — открыть только нужный раздел [SPEC](spec/SPEC.md) (номер раздела указан в doc-комментарии модуля Rust).
5. Перед правкой — [CONVENTIONS](CONVENTIONS.md) и skill `nxc-work-cycle`.
6. Прошлые находки по теме — поиск по [JOURNAL](JOURNAL.md) (`J-…`), чтобы не наступать на те же грабли.

## Команды
Все проверки сразу (параллельно, пропускает пройденные, итоги в `results/ch-results.txt`):
```bash
./scripts/starttest.sh
```
```bash
cargo test --workspace
```
```bash
cargo clippy --workspace --all-targets
```
```bash
cargo run --release -p nxc-sim -- emission
```
```bash
cargo run --release -p nxc-sim -- difficulty
```
```bash
cargo run --release -p nxc-sim -- timestamps
```
```bash
cargo run --release -p nxc-sim -- fallback
```
```bash
cargo run --release -p nxc-sim -- chainwork
```
```bash
cargo run --release -p nxc-sim -- supply
```
```bash
cargo run --release -p nxc-sim -- fallback-attack
```

## Программы
```bash
cargo build --release
```
`target/release/nxc-node` (узел), `nxc-wallet` (кошелёк), `nxc-miner` (майнер процессора), `nxc-stratum` (мост для видеокарт), `nxc-launcher` (всё сразу, меню в терминале). Как запускать — в начале их `main.rs`.

## Где что лежит
- `crates/nxc-consensus/` — чистые правила (без ввода-вывода).
- `crates/nxc-sim/` — симулятор, только читает правила.
- `crates/nxc-node`, `nxc-wallet`, `nxc-miner` — программы; карта всех ядер — [MODULES](MODULES.md).
- `docs/spec/SPEC.md` — ТЗ.
- `.claude/skills/` — skills проекта.
