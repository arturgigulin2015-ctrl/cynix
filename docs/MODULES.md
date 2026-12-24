# Карта модулей («ядра»)
Начинать с [AI_CONTEXT](AI_CONTEXT.md). Выбрать один модуль и читать только его документ (или doc-комментарий `lib.rs`/`main.rs`).

| Модуль | Крейт | Ответственность |
|---|---|---|
| [consensus](modules/consensus.md) | `crates/nxc-consensus` | **Ядро правил**: параметры, эмиссия, распределение, комиссии, залог, сложность, голосование, суммы |
| crypto | `crates/nxc-crypto` | Ядро криптографии: BLAKE3, Ed25519, слова BIP39, ключи SLIP-0010, адреса bech32m — `lib.rs`, `wallet_keys.rs` |
| state | `crates/nxc-state` | Счета, реестр узлов, `state_root`, отмена блока — `lib.rs` |
| chain | `crates/nxc-chain` | **Ядро сети**: транзакции, блоки, мемпул, проверка, реестр узлов и выплаты, реорганизации — `tx.rs`, `block.rs`, `mempool.rs`, `chain.rs`, `compact.rs` |
| pow | `crates/nxc-pow` | **Ядро майнинга**: RandomX, KawPoW — `lib.rs`, `kawpow.rs` |
| p2p | `crates/nxc-p2p` | **Ядро подключения**: выбор пиров, лимиты, протокол сообщений, команды окна — `lib.rs`, `proto.rs`, `app.rs` |
| node | `crates/nxc-node` | Узел: TCP, синхронизация, диск, майнинг в тестовых сетях, ответы на проверку хранения — `main.rs` |
| wallet | `crates/nxc-wallet` | **Ядро кошелька** и программа `nxc-wallet`: ключи, баланс, переводы, узлы, шифрование — `lib.rs`, `keystore.rs`, `main.rs` |
| miner | `crates/nxc-miner` | Майнер для процессора `nxc-miner` и мост для видеокарт `nxc-stratum` — `main.rs`, `bin/nxc-stratum.rs` |
| сайт | `crates/nxc-web-wallet`, `crates/nxc-web`, `crates/nxc-web-miner`, `web/wallet`, `web/blocks`, `web/mine` | Кошелёк в браузере, сайт с блоками, майнинг в браузере и шлюз к узлу; описание — [WEB](WEB.md) |
| bridge | `crates/nxc-bridge`, `bridge/` | Тестовый мост NXC → Ethereum: программа и контракт; описание — [BRIDGE](BRIDGE.md) |
| launcher | `crates/nxc-launcher` | Лаунчер в терминале: запускает узел, кошелёк, майнер, меню — `main.rs`; связь с программами — `lib.rs`; описание — [APP](APP.md) |
| [sim](modules/sim.md) | `crates/nxc-sim` | Прогоны правил на длинной дистанции, сравнение с цифрами SPEC |
