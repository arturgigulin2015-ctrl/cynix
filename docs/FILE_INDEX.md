# Индекс файлов
Исходники и конфигурация. Документы — в [README](README.md).

| Файл | Назначение |
|---|---|
| `Cargo.toml` | Workspace: крейты, edition 2024, линты (`unsafe_code`, `float_arithmetic` запрещены), оптимизация зависимостей в dev |
| `CLAUDE.md` | Постоянный контекст агента и обязательные правила |
| `scripts/starttest.sh` | Все проверки сразу; пропускает пройденные; итоги в `results/ch-results.txt`, вывод — `results/logs/` |
| `scripts/release.sh`, `scripts/build-*.sh` | Готовые сборки zip: Linux x64 (с окном), Linux ARM64, Windows; по умолчанию в `dist/` (не в git) |
| `assets/icons/`, `assets/logo/`, `assets/source/` | Значки, вшитые в программы; логотип отдельно; исходники пользователя (J-129) |
| **cynix-app** `src/main.rs`, `src/desktop.rs`, `src/app.ts`, `ui/` | Окно: запуск программ и команды; ярлык и значок по теме; экраны; страница, стили, переводы |
| `scripts/nodes_local.sh` | Проверка 3.8: 10 сценариев настоящих узлов, кошелька, майнера, моста и режима команд `--app` |
| `scripts/platforms.sh` | Golden `state_root` на доступных платформах |
| `scripts/audit.sh` | Автоматический аудит: unsafe, float, места остановки, зависимости, cargo audit |
| **nxc-launcher** `src/main.rs`, `src/lib.rs` | Лаунчер в терминале: меню; запуск программ `--app` и чтение их ответов (J-051) |
| **nxc-consensus** | |
| `src/params.rs` | Все числа сетей mainnet / testnet / regtest |
| `src/amount.rs` | Атомы, формат и разбор сумм |
| `src/emission.rs`, `split.rs`, `fee.rs`, `bond.rs` | Награда, доли, комиссии, залог узла |
| `src/algo.rs`, `lwma.rs`, `timestamp.rs`, `chainwork.rs` | Алгоритм, сложность, метки, вес цепи |
| `src/history.rs` | Окно хранения тел и высоты вызова проверки хранения |
| `src/versionbits.rs` | Голосование майнеров |
| **nxc-crypto** | |
| `src/lib.rs` | BLAKE3, Ed25519 |
| `src/wallet_keys.rs`, `src/bip39_english.txt` | BIP39, SLIP-0010, bech32m, адреса |
| **nxc-state** `src/lib.rs` | Счета, реестр узлов, созревание, `state_root`, отмена |
| **nxc-chain** | |
| `src/tx.rs` | Транзакции (coinbase, перевод, транзакции узлов) и их байты |
| `src/block.rs` | Заголовок, блок, `tx_root`, пути Меркла |
| `src/mempool.rs` | Мемпул подписанных транзакций |
| `src/chain.rs` | Проверка блока, реестр узлов и выплаты, ветки, шаблон, проверка работы (`Pow`) |
| `src/compact.rs` | Компактная пересылка блока |
| `tests/chain.rs` | Тесты на настоящей цепи, golden `state_root`, реестр узлов |
| **nxc-pow** `src/lib.rs`, `src/kawpow.rs` | RandomX (через `randomx-rs`), KawPoW на Rust, проверка и перебор nonce |
| **nxc-p2p** `src/lib.rs`, `src/proto.rs`, `src/app.rs` | Выбор пиров, лимиты, протокол сообщений, SOCKS5; язык команд окна `--app` (J-050) |
| **nxc-node** `src/main.rs`, `src/fill.rs` | Узел; тестовые полные блоки (regtest) |
| **nxc-wallet** `src/lib.rs`, `src/keystore.rs`, `src/main.rs` | Ядро кошелька, шифрование файла, программа `nxc-wallet` |
| **nxc-miner** `src/main.rs`, `src/lib.rs`, `src/bin/nxc-stratum.rs` | Майнер для процессора, общие функции, мост stratum |
| **nxc-sim** `src/*.rs` | Сценарии симулятора (см. [modules/sim.md](modules/sim.md)) |
| `.claude/skills/*/SKILL.md` | Skills проекта: цикл работы, правка консенсуса, симулятор |
