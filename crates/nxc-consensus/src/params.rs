//! Параметры сетей. Единственное место, где живут числа из SPEC.
//! Код консенсуса не содержит «магических» констант — только поля `Params`.

use crate::versionbits::Deployment;
use crate::amount::COIN;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Params {
    pub name: &'static str,
    /// SPEC 1: входит в подпись каждой транзакции. Значения — заглушки до genesis.
    pub chain_id: u32,
    /// SPEC 3.4/3.5: целевое время блока, секунды.
    pub block_time_secs: u64,

    // --- Эмиссия, SPEC 3.5 ---
    /// Жёсткий лимит монет в обращении, атомы.
    pub supply_cap: u64,
    /// Стартовая награда, атомы.
    pub base_reward: u64,
    /// Минимальная награда (хвост), атомы.
    pub tail_reward: u64,
    /// Полоса над лимитом, ‱ от лимита: хвостовая награда может вывести монеты за лимит; в этой
    /// полосе доля фонда в комиссии падает до 0, сжигание растёт до максимума (J-073).
    pub overflow_band_bps: u64,
    /// Монеты упёрлись в потолок (выпускать некуда): майнеру столько платит фонд — не новые монеты (J-075).
    pub ceiling_fund_reward: u64,
    /// Шаг округления награды вниз, атомы.
    pub reward_step: u64,
    /// Награда фиксируется на эпоху из стольких блоков.
    pub reward_epoch: u64,

    // --- Распределение награды за блок, SPEC 4.1 (J-018) ---
    /// Доли награды в процентах; майнер получает остаток (100 − остальные).
    pub reward_node_percent: u64,
    pub reward_fund_percent: u64,
    /// Не выпускается: `circulating_supply` на эту часть не растёт.
    pub reward_unminted_percent: u64,

    // --- Комиссии, SPEC 2.4, 4.1 (J-018) ---
    /// Минимальная комиссия транзакции, атомы.
    pub min_fee: u64,
    /// Минимальная комиссия берётся за каждые столько байт транзакции (J-029).
    pub fee_size_bytes: u64,
    /// С этой заполненности лимита (‱) регулирование идёт в полную силу (J-076: 45 млн).
    pub fee_knee_bps: u64,
    /// С этой заполненности (‱) регулирование начинается мягко (J-076: 40 млн).
    pub fee_soft_knee_bps: u64,
    /// Сколько процентов пути от «до порога» к «на лимите» проходит мягкая зона.
    pub fee_soft_share_percent: u64,
    /// Комиссия в сотых долях процента от суммы перевода: до порога и ровно на лимите.
    pub fee_rate_low_bps: u64,
    pub fee_rate_high_bps: u64,
    /// Доля комиссии фонду, %: до порога и на лимите. Майнеру — `fee_miner_percent`, остальное сжигается.
    pub fee_fund_low_percent: u64,
    pub fee_fund_high_percent: u64,
    pub fee_miner_percent: u64,

    // --- Блоки и мемпул, SPEC 2.2, 2.4 (этап 2) ---
    /// Максимальный размер блока (заголовок + транзакции), байт.
    pub max_block_bytes: u64,
    /// Награда (майнеру, фонду, узлам) тратится не раньше чем через столько блоков.
    pub coinbase_maturity: u64,
    /// Максимальная длина `memo` перевода, байт.
    pub max_memo_bytes: u64,
    /// Лимит мемпула, байт. При переполнении вытесняются транзакции с наименьшей комиссией.
    pub mempool_max_bytes: u64,
    /// Мемпул не берёт транзакцию с nonce дальше текущего больше чем на столько: такие
    /// нельзя включить в блок, а место они занимают бесплатно (решение агента, J-026).
    pub mempool_max_nonce_gap: u64,
    /// `FUND_ADDRESS` (SPEC 4.1).
    pub fund_address: [u8; 32],
    /// `OWNER_ADDRESS` (J-110): с адреса фонда сеть принимает перевод только сюда — даже с
    /// украденными словами фонда вывести на чужой адрес нельзя.
    pub fund_owner: [u8; 32],
    /// Смена адреса фонда в работающей сети (J-113): блоки ниже `fund_switch_height` платят на
    /// `fund_address_old` — так старые блоки проверяются как раньше. В новой сети высота 0.
    pub fund_switch_height: u64,
    pub fund_address_old: [u8; 32],
    /// Каждую эпоху узлов столько десятитысячных долей баланса фонда сеть сама добавляет в пул
    /// узлов (J-110): фонд платит узлам с залогом без ключа и не пустеет (1% в сутки).
    pub fund_node_share_bps: u64,

    // --- Узлы, SPEC 4.2 ---
    /// Нижняя граница залога узла, атомы.
    pub min_bond: u64,
    /// Залог = столько наград за блок (J-025). Узлов в равновесии ~ доля узлов × блоков в году / множитель / доход.
    pub bond_reward_multiple: u64,
    /// SPEC 4.3: эпоха узлов, блоков. В конце эпохи `node_pool` делится поровну.
    pub node_epoch: u64,
    /// SPEC 4.3 (J-118): у каждого узла свой случайный момент проверки в эпохе (из хеша первого
    /// блока эпохи — заранее не знает никто); ответ принимается только в стольких блоках от него.
    pub proof_window: u64,
    /// Доля пула узлов бесплатным узлам (без залога), % (J-118); остальное — узлам с залогом.
    /// Фальшивые бесплатные узлы делят только эту долю и платят комиссию за каждый ответ.
    pub node_free_share_percent: u64,
    /// SPEC 4.2: залог возвращается через столько блоков после выхода (~7 суток).
    pub bond_unlock: u64,
    /// SPEC 4.2: столько эпох подряд без ответа — узел снимается, залог возвращается.
    pub max_missed_epochs: u64,
    /// Транзакция в ответе узла не длиннее (самая длинная — сам ответ узла с memo-подобным телом).
    pub max_proof_tx_bytes: u64,

    // --- Временные метки, SPEC 3.4 ---
    /// Метка блока должна быть больше медианы стольких предыдущих меток.
    pub mtp_window: u64,
    /// Насколько метка может опережать часы узла, секунды.
    pub future_time_limit: u64,

    // --- Запасной выход, SPEC 3.2 (J-011) ---
    /// Через столько секунд после метки родителя блок можно найти любым алгоритмом.
    pub fallback_after: u64,

    // --- Реорганизации, SPEC 4.4 ---
    /// Узел сам не переключается на ветку, которая расходится глубже стольких обычных блоков (J-151).
    pub max_reorg_depth: u64,
    /// Полный узел хранит тела только последних стольких блоков; заголовки и состояние —
    /// всегда (J-030). Проверка хранения узла спрашивает только из этого окна.
    pub history_keep_blocks: u64,

    // --- Сеть (политика узла, SPEC 7; J-032) ---
    /// Исходящих пиров; не больше одного из подсети /16.
    pub outbound_peers: u64,
    /// В таблице известных адресов — не больше стольких из одной подсети /16: атакующий с
    /// тысячами адресов в немногих подсетях не вытесняет честных (как addrman в Bitcoin).
    pub addrs_per_group: u64,
    /// Адресная книга узла (J-116): столько адресов помнит и хранит на диске; соединений всего
    /// (входящие узлы и кошельки) — не больше `max_connections`.
    pub addr_book_size: u64,
    pub max_connections: u64,
    /// Сообщений в секунду от одного пира и запас на всплеск; сверх — сообщение отбрасывается.
    pub msg_rate_per_sec: u64,
    pub msg_burst: u64,
    /// Пир, превысивший лимит столько раз подряд, отключается.
    pub msg_strikes_to_ban: u64,

    // --- Кошелёк, SPEC 1 (J-043) ---
    /// `coin_type` в пути ключей `m/44'/coin_type'/account'/0'/index'`.
    pub wallet_coin_type: u32,

    // --- Работа майнера, SPEC 3.2 (J-041) ---
    /// Узел обязан проверять работу майнера (RandomX/KawPoW). В regtest выключено: блоки без работы.
    pub check_pow: bool,
    /// Ключ RandomX — хеш блока на высоте, кратной стольким блокам…
    pub rx_seed_interval: u64,
    /// …взятого с отставанием на столько блоков (как в Monero: ключ известен заранее).
    pub rx_seed_lag: u64,

    // --- Синхронизация, SPEC 7.2 (J-038) ---
    /// Блоков в одном куске, который просят у одного пира.
    pub sync_range_blocks: u64,
    /// Кусков, запрошенных у одного пира без ожидания ответа.
    pub sync_in_flight: u64,
    /// Качаем не дальше стольких блоков вперёд от последнего принятого: ограничивает память
    /// (полные блоки 1 МБ → не больше ~1 ГБ в очереди).
    pub sync_window_blocks: u64,
    /// Хешей в одном ответе на локатор.
    pub sync_hashes_per_reply: u64,
    /// Кусок без нового блока дольше стольких мс отдаётся другому пиру (SPEC 7.3, Tor).
    pub sync_stall_ms: u64,

    // --- Сложность, SPEC 3.3 ---
    /// Окно LWMA: столько последних блоков ЭТОГО алгоритма.
    pub lwma_window: u64,
    /// Окно по обстановке (J-022): смотрим среднее время решения последних стольких блоков алгоритма.
    pub lwma_trigger_blocks: u64,
    /// Блоки медленные (майнеры ушли): среднее ≥ `percent`% от T → окно. Сокращаем сильно,
    /// чтобы сложность быстро упала и сеть не тормозила.
    pub lwma_slow_mid_percent: u64,
    pub lwma_slow_mid_window: u64,
    pub lwma_slow_strong_percent: u64,
    pub lwma_slow_strong_window: u64,
    /// Блоки быстрые (пришла мощность): среднее ≤ `percent`% от T → окно. Сокращаем осторожно:
    /// ложь метками «в прошлое» тоже выглядит как быстрые блоки. Окно, равное `lwma_window`, — без смены.
    pub lwma_fast_mid_percent: u64,
    pub lwma_fast_mid_window: u64,
    pub lwma_fast_strong_percent: u64,
    pub lwma_fast_strong_window: u64,
    /// Время решения ограничивается диапазоном [−k·T, k·T].
    pub solvetime_clamp: u64,
    /// Доля времени «от родителя» во времени решения, %; остальное — половина времени
    /// от блока на 2 назад (J-017). 100 — только от родителя.
    pub lwma_parent_weight_percent: u64,
    /// Поправка LWMA в процентах: без неё среднее время блока на ~1.3% выше цели (J-007).
    pub lwma_adjust_percent: u128,
    /// Сложность (ожидаемое число хешей на блок) не ниже этого значения.
    pub min_difficulty: u128,
    /// …и не выше этого. 2^96 ≈ 6.6·10^26 H/s при T = 120 с — недостижимо,
    /// зато все промежуточные произведения LWMA помещаются в u128.
    pub max_difficulty: u128,
    /// Стартовая сложность [RandomX, KawPoW] до появления блоков алгоритма.
    pub initial_difficulty: [u128; 2],
    /// Сложность не подстраивается: всегда `initial_difficulty` (только testnet — блоки у одного
    /// процессора идут ровно и часто; решение пользователя, J-059). В mainnet — LWMA.
    pub fixed_difficulty: bool,
    /// Лёгкий блок перевода (SPEC 3.7, J-065, J-144): в mainnet и testnet включён.
    pub light_blocks: bool,
    /// Сложность лёгкого блока: ожидаемое число хешей BLAKE3.
    pub light_difficulty: u128,
    /// Лёгкий блок — не раньше чем через столько секунд после родителя.
    pub light_gap_secs: u64,
    /// Переводов в лёгком блоке: от 1 до стольких.
    pub light_max_txs: u64,
    /// Доплата за срочность каждого перевода в лёгком блоке, атомы (сжигается вместе со всей комиссией).
    pub light_surcharge: u64,
    /// Доплата растёт на столько процентов за каждый перевод того же отправителя в лёгких
    /// блоках за последние `light_window_secs` секунд (J-066).
    pub light_escalation_percent: u64,
    /// Не больше стольких переводов одного отправителя в одном лёгком блоке — спамер с большой
    /// комиссией не займёт все места (J-068).
    pub light_max_per_sender: u64,
    pub light_window_secs: u64,
    /// «Забрать созревающее» (J-097): бесплатный пустой перевод себе в лёгком блоке у счёта с
    /// созревающими наградами. Выключено решением пользователя (J-098); код оставлен.
    pub light_claim: bool,
    /// Почтовый ящик синхронизации устройств на узле (J-079): сообщение живёт столько секунд,
    /// не длиннее `devsync_item_bytes`, в ящике не больше `devsync_box_items`, ящиков не больше `devsync_boxes`.
    /// Узел хранит только зашифрованные байты и не знает, чьи они.
    /// Рынок сделок (SPEC 4.5, J-083). Залог предложения и залог того, кто его принял;
    /// меняется решением сети по цене монеты (дороже монета — меньше залог), не больше `market_bond_max`.
    pub market_bond: u64,
    pub market_bond_max: u64,
    /// Текст предложения — не длиннее; предложений одного кошелька сразу — не больше.
    pub market_text_bytes: u64,
    pub market_offers_per_wallet: u64,
    /// Правило узла, не сети: с одного IP на рынок пускаются не больше стольких кошельков.
    pub market_wallets_per_ip: u64,
    /// Непринятое предложение живёт столько блоков (2 суток), начатая сделка — столько (7 суток).
    pub market_offer_blocks: u64,
    pub market_deal_blocks: u64,
    /// Чат сделки на узлах (J-127, правило узла, не сети). Срок хранения — `chat_ttl`: переписка одного
    /// участника до `chat_free_bytes` живёт `chat_ttl_secs`, дальше обратно пропорционально размеру;
    /// больше `chat_max_bytes` — удаляются самые старые сообщения. Размер — зашифрованные байты сообщений.
    pub chat_ttl_secs: u64,
    pub chat_free_bytes: u64,
    pub chat_max_bytes: u64,
    /// Одно сообщение не длиннее; одного участника — не больше стольких за минуту.
    pub chat_item_bytes: u64,
    pub chat_per_minute: u64,
    /// Время сообщения может обгонять часы узла не больше чем на столько секунд.
    pub chat_future_secs: u64,
    /// Чат закрытой сделки удаляется через столько секунд (запас на смену ветки).
    pub chat_closed_secs: u64,
    /// Узел хранит переписку не больше стольких участников (по одной на участника сделки).
    pub chat_sides: u64,
    /// Запросы на подпись счёта с несколькими подписями (SPEC 2.5; правило узла): сколько хранить,
    /// сколько открытых запросов у одного участника на один счёт и всего на узле.
    pub multi_ttl_secs: u64,
    pub multi_per_signer: u64,
    pub multi_max: u64,
    /// Сейф с меняющимся составом (SPEC 2.6): участников и подписей не больше, длина названия и имени в заявке.
    pub vault_max_members: u64,
    pub vault_max_sigs: u64,
    pub vault_name_bytes: u64,
    /// Заявок на вход в один сейф (правило узла); ещё столько же — от тех, у кого есть монеты.
    pub vault_joins: u64,

    // --- Замок на монеты, SPEC 2.7 ---
    /// Меньше запереть нельзя: иначе состояние сети забили бы пустыми замками.
    pub lock_min_amount: u64,
    /// Самый долгий срок замка.
    pub lock_max_secs: u64,
    /// Просроченных замков возвращается за блок не больше: остальные — в следующих.
    pub lock_expire_per_block: u64,
    /// Правило кошелька: ближе к сроку секрет не раскрывать — блок может не успеть.
    pub lock_margin_secs: u64,
    /// Мост в Ethereum (docs/BRIDGE.md; правило моста, не сети): перевод на мост считается надёжным,
    /// когда над ним столько обычных блоков (лёгкие не в счёт — их вес 0); меньше `bridge_min` — возврат.
    pub bridge_confirmations: u64,
    pub bridge_min: u64,
    pub devsync_ttl_secs: u64,
    pub devsync_item_bytes: u64,
    pub devsync_box_items: u64,
    pub devsync_boxes: u64,
    /// Монеты на счетах в genesis: (ключ, атомы). Только тестовые сети — для проверок
    /// людьми без майнинга (J-054). В mainnet пусто: все монеты — только майнингом.
    /// Время начального блока. Блок обязан быть позже него и не впереди часов узла, поэтому до
    /// этого времени в сети не может появиться ни одного блока: это и есть дата запуска.
    pub genesis_time: u64,
    /// Случайное число в начальном блоке (`pow_extra`). В mainnet публикуется только в день запуска:
    /// без него начальный блок не вычислить и нельзя тайно накопить блоки заранее, даже зная дату (J-150).
    pub genesis_secret: [u8; 32],
    pub genesis_funds: &'static [([u8; 32], u64)],
    /// Кому и сколько создаёт первый намайненный блок: подарки и призы (SPEC 3.8, 3.9). Вписывается в день запуска.
    pub launch_gifts: &'static [([u8; 32], u64)],
    /// Адреса узлов для первого подключения («host:port»), если пиры не заданы вручную.
    /// Временно — пока нет автоматического поиска узлов (J-055).
    pub seed_peers: &'static [&'static str],

    // --- Голосование, SPEC 12.3 / 12.6 ---
    pub vote_window: u64,
    pub vote_threshold: u64,
    pub vote_lock_in_windows: u64,
    /// Предложения, известные этой версии программы (SPEC 12.2). Завершённые не удалять, пока не
    /// прошло `vote_lock_in_windows + 1` окон: иначе их бит покажется чужим обновлением.
    pub deployments: &'static [Deployment],
}

/// Подарок к запуску (SPEC 3.8, решение пользователя, J-153): сколько монет получает каждый из списка.
pub const LAUNCH_GIFT: u64 = 500 * COIN;
/// Мест в списке не больше.
pub const LAUNCH_GIFT_MAX: usize = 100;
/// Условия записи (правило шлюза, не сети): столько намайненных блоков и переводов
/// на другие счета в тестовой сети, до этого времени
/// (01.01.2027 10:00 UTC — за 2 часа до запуска, чтобы успеть вписать список), столько мест с одного адреса сети.
pub const LAUNCH_GIFT_BLOCKS: u64 = 1;
pub const LAUNCH_GIFT_SENDS: u64 = 5;
pub const LAUNCH_GIFT_UNTIL: u64 = 1_798_797_600;
pub const LAUNCH_GIFT_PER_IP: u64 = 3;

/// Розыгрыш к запуску (SPEC 3.9, решение пользователя, J-158): призы за три места.
pub const RAFFLE_PRIZES: [u64; 3] = [10_000 * COIN, 5_000 * COIN, 2_500 * COIN];
/// Секторов на колесе не больше; если записалось больше — остаются самые крупные.
pub const RAFFLE_MAX: usize = 100;
/// Меньше этого в розыгрыш не записать: иначе мелочью заняли бы все сектора.
pub const RAFFLE_MIN: u64 = COIN;
/// Запись до 01.01.2027 08:00 UTC, замки открываются в момент запуска — 12:00 UTC.
pub const RAFFLE_UNTIL: u64 = 1_798_790_400;
pub const RAFFLE_UNLOCK: u64 = 1_798_804_800;

/// Пробное голосование тестовых сетей: ничего не меняет, только показывает, что голосование работает (J-135).
const TEST_VOTE: &[Deployment] = &[Deployment { name: "test-vote", bit: 0, start_height: 0, timeout_height: 262_800 }];

impl Params {
    /// Сколько секунд узлы хранят сообщения участника сделки, если вся его переписка — `bytes` (J-127).
    pub const fn chat_ttl(&self, bytes: u64) -> u64 {
        if bytes <= self.chat_free_bytes { self.chat_ttl_secs } else { self.chat_ttl_secs * self.chat_free_bytes / bytes }
    }

    /// Адрес фонда для блока `height` (J-113).
    pub const fn fund_at(&self, height: u64) -> [u8; 32] {
        if height < self.fund_switch_height { self.fund_address_old } else { self.fund_address }
    }

    /// Это адрес фонда (нынешний или прежний) — к нему правила «вывод только владельцу».
    pub fn is_fund(&self, a: &[u8; 32]) -> bool {
        *a == self.fund_address || (self.fund_switch_height > 0 && *a == self.fund_address_old)
    }

    /// Сеть уже запущена к моменту `now` (секунды Unix).
    pub const fn launched(&self, now: u64) -> bool {
        now >= self.genesis_time
    }

    /// Назначенное время запуска; `None` — ещё не назначено.
    pub const fn launch_time(&self) -> Option<u64> {
        if self.genesis_time == LAUNCH_NOT_SET { None } else { Some(self.genesis_time) }
    }

    /// Блоков в году при целевом времени блока.
    pub const fn blocks_per_year(&self) -> u64 {
        365 * 24 * 3600 / self.block_time_secs
    }
}

/// Дата запуска ещё не назначена (2096 год — заведомо не наступит случайно). Перед запуском
/// заменить в `MAINNET.genesis_time`; что ещё для этого нужно — docs/LAUNCH.md.
pub const LAUNCH_NOT_SET: u64 = 4_000_000_000;
/// Заглушки фонда: ключей к ним нет ни у кого, монеты на них пропали бы.
const NO_FUND: [u8; 32] = [0xF0; 32];
const NO_FUND_OWNER: [u8; 32] = [0xF1; 32];

pub const MAINNET: Params = Params {
    name: "mainnet",
    chain_id: 1,
    block_time_secs: 120,
    supply_cap: 50_000_000 * COIN,
    base_reward: 50 * COIN,
    // Хвостовая награда у лимита — 0.6 NXC (решение пользователя, J-072; было 0.1).
    tail_reward: 6 * COIN / 10,
    // 20 ‱ = 0.2% лимита = 100 000 NXC: на 50.1 млн сгорает всё, кроме доли майнера.
    overflow_band_bps: 20,
    // У потолка 50.1 млн майнеру 0.4 NXC из фонда — редкий случай, обычно сжигание не пускает к потолку.
    ceiling_fund_reward: 4 * COIN / 10,
    reward_step: COIN / 100,
    reward_epoch: 10,
    reward_node_percent: 12,
    reward_fund_percent: 5,
    reward_unminted_percent: 4,
    min_fee: COIN / 10_000,
    // Обычный перевод без memo — 159 байт: одна единица; memo 256 — три (J-029).
    fee_size_bytes: 160,
    // Сжигание с запасом до потолка (J-076): мягко с 40 млн (четверть пути), в полную силу с 45 млн.
    fee_knee_bps: 9_000,
    fee_soft_knee_bps: 8_000,
    fee_soft_share_percent: 25,
    fee_rate_low_bps: 25,
    fee_rate_high_bps: 100,
    fee_fund_low_percent: 80,
    fee_fund_high_percent: 50,
    fee_miner_percent: 10,
    max_block_bytes: 1_000_000,
    // 10, а не 100 — решение пользователя (J-148): первая награда доступна примерно через 20 минут.
    coinbase_maturity: 10,
    max_memo_bytes: 256,
    // В SPEC значения нет — решение агента (J-026): как в Bitcoin, ~300 полных блоков.
    mempool_max_bytes: 300_000_000,
    mempool_max_nonce_gap: 64,
    // Кошелёк фонда пользователя: 24 слова, два пароля (J-146).
    fund_address: [
        0x03, 0x67, 0x80, 0xc0, 0x78, 0xed, 0xa1, 0xef, 0x63, 0x79, 0xb7, 0xd2, 0x6a, 0xd8, 0x46, 0xfa, 0xbc, 0xba, 0xee, 0xe0, 0x46, 0x28, 0xa6, 0xab, 0xc4, 0x8a, 0x87, 0x44,
        0x0c, 0x95, 0x3e, 0xd6,
    ],
    // Личный кошелёк пользователя: только сюда фонд может отправлять деньги.
    fund_owner: [
        0xf4, 0xa8, 0xa2, 0x5b, 0x6d, 0x62, 0xc4, 0xa3, 0x4c, 0x0c, 0xc1, 0x0f, 0x32, 0xbd, 0x0c, 0x5a, 0x84, 0x34, 0x1a, 0xb3, 0x23, 0x60, 0x00, 0x3a, 0xcc, 0xab, 0xb3, 0x03,
        0xed, 0x01, 0x4a, 0xa8,
    ],
    fund_switch_height: 0,
    fund_address_old: NO_FUND,
    fund_node_share_bps: 100,
    min_bond: 10 * COIN,
    // 10 (J-107, решение пользователя): ~28 000 узлов при доходе 10% в год; было 100 — ~2 800 (J-025).
    bond_reward_multiple: 10,
    node_epoch: 720,
    proof_window: 5,
    node_free_share_percent: 10,
    bond_unlock: 5_040,
    max_missed_epochs: 3,
    max_proof_tx_bytes: 2_048,
    mtp_window: 11,
    future_time_limit: 120,
    // 10T: при 6T (720) LWMA теряла хвост долгих блоков, сеть шла на 0.8% медленнее (J-012).
    fallback_after: 1_200,
    max_reorg_depth: 100,
    // 60 суток: даже при полных блоках ~43 ГБ, за 10 лет вместе с заголовками и состоянием < 200 ГБ.
    history_keep_blocks: 43_200,
    outbound_peers: 8,
    addrs_per_group: 8,
    addr_book_size: 1_000,
    max_connections: 200,
    msg_rate_per_sec: 50,
    msg_burst: 200,
    msg_strikes_to_ban: 100,
    // Не зарегистрирован в SLIP-44 — зарегистрировать перед запуском (J-043).
    wallet_coin_type: 9_393,
    check_pow: true,
    rx_seed_interval: 2_048,
    rx_seed_lag: 64,
    sync_range_blocks: 100,
    sync_in_flight: 2,
    sync_window_blocks: 1_000,
    sync_hashes_per_reply: 2_000,
    sync_stall_ms: 10_000,
    lwma_window: 60,
    lwma_trigger_blocks: 10,
    lwma_slow_mid_percent: 150,
    lwma_slow_mid_window: 30,
    lwma_slow_strong_percent: 200,
    lwma_slow_strong_window: 15,
    lwma_fast_mid_percent: 67,
    lwma_fast_mid_window: 60,
    lwma_fast_strong_percent: 50,
    lwma_fast_strong_window: 45,
    solvetime_clamp: 6,
    lwma_adjust_percent: 99,
    lwma_parent_weight_percent: 50,
    min_difficulty: 1,
    max_difficulty: 1 << 96,
    // Старт посилен одному компьютеру без видеокарты, дальше LWMA. Занизить безопаснее, чем завысить (J-019, J-147).
    initial_difficulty: [8_000, 20_000],
    // Дата вписывается незадолго до запуска: известный заранее начальный блок позволил бы тайно копить блоки.
    genesis_time: 1_798_804_800,
    genesis_secret: [0x03, 0xf9, 0x8e, 0xe7, 0x96, 0x2f, 0x55, 0x07, 0x99, 0xcc, 0x38, 0xb9, 0x22, 0xb6, 0xa9, 0xe8, 0xaf, 0x95, 0xa7, 0x4f, 0x0e, 0x06, 0x1d, 0x62, 0xca, 0xc9, 0x13, 0xbd, 0x1a, 0xc5, 0x4b, 0xa4], // вписывается вместе с датой в день запуска
    genesis_funds: &[],
    launch_gifts: &[
        ([236, 46, 71, 68, 101, 1, 197, 88, 182, 108, 70, 46, 80, 67, 129, 113, 120, 35, 44, 1, 96, 197, 191, 59, 201, 42, 50, 239, 83, 63, 183, 10], 1050000000000), // M1ASHYW3R9Q8Z43DNVGCH9QSUPW9UZXTQPVRZM7W7F9GEW75ELKU9QHNJF7H
        ([210, 160, 149, 42, 0, 236, 249, 206, 254, 223, 50, 178, 18, 117, 250, 225, 216, 160, 91, 244, 132, 187, 189, 195, 214, 181, 251, 129, 89, 139, 96, 103], 50000000000), // M162SF22SQANUUALKLX2EPYA06U8V2QKL5SJAMMS7KKHACZKVTVPNSV66E44
        ([233, 55, 235, 42, 210, 165, 2, 192, 113, 124, 6, 75, 114, 202, 31, 204, 157, 189, 117, 83, 57, 194, 187, 39, 140, 104, 80, 19, 243, 34, 184, 4], 50000000000), // M1AYM7K2KJ55PVQUTUQE9H9JSLEJWM6A2N88PTKFUVDPGP8UEZHQZQ8RRSWF
        ([220, 151, 141, 21, 37, 241, 85, 141, 194, 217, 0, 248, 225, 64, 70, 231, 100, 6, 133, 136, 227, 207, 72, 143, 57, 161, 24, 7, 126, 194, 128, 135], 50000000000), // M1MJTC69F9792CMSKEQRUWZSZXUAJQDPVGU0853REE5YVQWLKZSZRSDUNZYS
        ([34, 136, 23, 168, 88, 2, 252, 35, 162, 176, 227, 136, 128, 181, 29, 53, 109, 232, 73, 13, 229, 130, 4, 19, 193, 164, 237, 140, 209, 197, 146, 165], 50000000000), // M1Y2YP02ZCQT7Z8G4SUWYGPDGAX4K7SJGDUKPQGY7P5NKCE5W9J2JS8WPKYW
        ([120, 202, 175, 212, 169, 28, 128, 144, 132, 120, 10, 245, 74, 73, 62, 126, 209, 168, 64, 228, 129, 180, 42, 135, 216, 95, 148, 201, 51, 29, 14, 68], 50000000000), // M10R92L49FRJQFPPRCPT655JF70MG6SS8YSX6Z4P7CT72VJVCAPEZQ025YJM
        ([11, 82, 96, 235, 197, 184, 209, 121, 26, 156, 103, 71, 55, 27, 222, 159, 120, 187, 99, 250, 194, 230, 140, 233, 137, 103, 181, 180, 14, 42, 249, 147], 50000000000), // M1PDFXP679HRGHJX5UVARNWX77NAUTKCL6CTNGE6VFV76MGR32LXFSL8J7DN
        ([186, 89, 58, 71, 121, 168, 94, 12, 100, 41, 185, 142, 221, 113, 215, 21, 207, 238, 150, 221, 189, 160, 214, 81, 30, 231, 157, 7, 190, 39, 45, 209], 500000000000), // M1HFVN53ME4P0QCEPFHX8D6UWHZH87A9KAHKSDV5G7U7WS00389HGSGUP0G4
        ([42, 253, 226, 96, 91, 71, 33, 214, 221, 243, 157, 166, 204, 192, 97, 80, 244, 111, 38, 154, 198, 26, 152, 66, 149, 201, 57, 159, 52, 30, 35, 100], 250000000000), // M19T77YCZMGUSADH0NNKNVESRP2R6X7F56CCDFSS54EYUE7DQ7YDJQE3P5W7
    ], // вписывается вместе с датой в день запуска
    fixed_difficulty: false,
    // Мини-блок перевода: перевод проходит и без майнеров (решение пользователя, J-144).
    light_blocks: true,
    light_difficulty: 10_000_000,
    light_gap_secs: 30,
    light_max_txs: 50,
    // Доплата — как минимальная комиссия; +10% за каждый свой быстрый перевод за 10 минут (J-066).
    light_surcharge: COIN / 10_000,
    light_escalation_percent: 10,
    light_max_per_sender: 5,
    light_window_secs: 600,
    light_claim: false,
    market_bond: 10 * COIN,
    market_bond_max: 300 * COIN,
    market_text_bytes: 500,
    market_offers_per_wallet: 2,
    market_wallets_per_ip: 30,
    market_offer_blocks: 1_440,
    market_deal_blocks: 5_040,
    chat_ttl_secs: 7 * 86_400,
    chat_free_bytes: 8 * 1_024,
    chat_max_bytes: 64 * 1_024,
    chat_item_bytes: 512,
    chat_per_minute: 20,
    chat_future_secs: 120,
    chat_closed_secs: 3_600,
    chat_sides: 2_048,
    multi_ttl_secs: 7 * 86_400,
    multi_per_signer: 3,
    multi_max: 2_048,
    vault_max_members: 1_000,
    vault_max_sigs: 100,
    vault_name_bytes: 60,
    vault_joins: 50,
    lock_min_amount: COIN / 100,
    lock_max_secs: 30 * 24 * 3_600,
    lock_expire_per_block: 1_000,
    lock_margin_secs: 1_800,
    bridge_confirmations: 100, // глубже цепь не перестраивается (`max_reorg_depth`)
    bridge_min: COIN,
    devsync_ttl_secs: 120,
    devsync_item_bytes: 512,
    devsync_box_items: 4,
    devsync_boxes: 4096,
    // Узел пользователя на сервере (служба `cynix-main`).
    seed_peers: &["92.5.151.79:9343"],
    vote_window: 5040,
    vote_threshold: 4536,
    vote_lock_in_windows: 4,
    deployments: &[],
};

/// Ключ общего тестового кошелька прежней testnet (адрес M1DPQ2T6HTHC06UF6LTPDR9GP63T8L9D740YZFZLKCGEUXWQ245Z7S05S65U).
pub const TESTNET_FAUCET: [u8; 32] = [
    0x68, 0x40, 0xa5, 0xea, 0xeb, 0xbe, 0x1f, 0xae, 0x27, 0x5f, 0x58, 0x5a, 0x32, 0xa0, 0x3a, 0x8a, 0xcf, 0xf2, 0xb7, 0xd5, 0x79, 0x04, 0x91, 0x7e, 0xd8, 0x46,
    0x78, 0x67, 0x01, 0x55, 0xa0, 0xbd,
];

/// Не сеть, а набор правил для тестов: прежняя тестовая сеть с лёгкими блоками (проект SPEC 3.7),
/// постоянной сложностью и монетами в genesis. Узлы её не запускают.
pub const TRIAL: Params = Params {
    genesis_secret: [0; 32],
    name: "trial",
    chain_id: 2,
    lock_margin_secs: 120,
    vote_window: 720,
    vote_threshold: 540,
    vote_lock_in_windows: 1,
    deployments: TEST_VOTE,
    // Один процессор находит блок за ~2 мин: RandomX лёгкий режим ~70 хеш/с (J-041),
    // KawPoW проверочный код на процессоре ~160 хеш/с (J-042).
    initial_difficulty: [8_000, 20_000],
    // Награда созревает за 10 блоков (~20 мин при блоке раз в 2 мин), а не за 100: монеты testnet
    // ничего не стоят, а проверять переводы с намайненного удобнее (решение пользователя, J-058).
    coinbase_maturity: 10,
    // Сложность testnet — всегда стартовая (J-059): у одного процессора блок за секунды, без скачков.
    fixed_difficulty: true,
    // Лёгкие блоки перевода — проверка проекта SPEC 3.7 (J-065). Компьютер — несколько секунд.
    light_blocks: true,
    light_difficulty: 10_000_000, // в 2 раза легче (J-067)
    light_gap_secs: 30,
    light_max_txs: 50,
    // Доплата — как минимальная комиссия; +10% за каждый свой быстрый перевод за 10 минут (J-066).
    light_surcharge: COIN / 10_000,
    light_escalation_percent: 10,
    light_max_per_sender: 5,
    bridge_confirmations: 10,
    market_bond: COIN,
    light_window_secs: 600,
    // Тестовый кошелёк с монетами (J-054): слова выданы пользователю для проверок переводов.
    genesis_time: 1_700_000_000,
    genesis_funds: &[(TESTNET_FAUCET, 10_000 * COIN)],
    // Узел пользователя на сервере, всегда включён (J-054, J-055).
    seed_peers: &["92.5.151.79:9333"],
    // SLIP-44: 1 — общий coin_type тестовых сетей.
    wallet_coin_type: 1,
    // Фонд testnet — кошелёк пользователя на 24 слова с двумя паролями (J-113), с блока 200;
    // блоки 1–199 платили на прежнюю заглушку.
    fund_address: [
        0xea, 0xfd, 0xe8, 0xe7, 0x05, 0x91, 0x00, 0x57, 0x42, 0xea, 0xf6, 0x2a, 0xcf, 0x94, 0x40, 0x30, 0xda, 0x2a, 0x9e, 0xc3, 0xe9, 0x9e, 0x40, 0xc2, 0x73, 0xca, 0x01, 0x51,
        0xfc, 0xa9, 0x1c, 0x8b,
    ],
    fund_switch_height: 200,
    // Личный адрес вывода из фонда testnet — кошелёк пользователя testarturwolet (J-113).
    fund_owner: [
        0xa9, 0xe0, 0x11, 0x35, 0xb7, 0xb4, 0x5f, 0xfe, 0x96, 0x1c, 0xe7, 0x0f, 0x25, 0xa0, 0x5e, 0x40, 0x15, 0xba, 0x45, 0x84, 0x6d, 0x9d, 0xf0, 0xb9, 0x13, 0x61, 0xbc, 0xb9,
        0xe7, 0x1f, 0x42, 0xf0,
    ],
    ..MAINNET
};

/// Тестовая сеть — репетиция настоящей (J-143): правила те же, начата заново 24.12.2026 с датой старта.
/// Отличия: своё имя и номер, короткие окна голосования, адреса фонда.
pub const TESTNET: Params = Params {
    // Список вписывают в основную сеть; унаследовать его нельзя — прежняя тестовая цепь стала бы неверной (J-158).
    launch_gifts: &[],
    genesis_secret: [0; 32],
    name: "testnet",
    // 2 — прежняя тестовая сеть (до J-143): её узлы и переводы сюда не подходят.
    chain_id: 4,
    vote_window: 720,
    vote_threshold: 540,
    vote_lock_in_windows: 1,
    deployments: TEST_VOTE,
    // 25.12.2026 11:16 UTC (13:16 у пользователя): начата заново с созреванием 10 блоков (J-148).
    genesis_time: 1_798_197_360,
    // Узел пользователя на сервере, всегда включён (J-054, J-055).
    seed_peers: &["92.5.151.79:9333"],
    // SLIP-44: 1 — общий coin_type тестовых сетей.
    wallet_coin_type: 1,
    // Фонд testnet — кошелёк пользователя на 24 слова с двумя паролями (J-113).
    fund_address: [
        0xea, 0xfd, 0xe8, 0xe7, 0x05, 0x91, 0x00, 0x57, 0x42, 0xea, 0xf6, 0x2a, 0xcf, 0x94, 0x40, 0x30, 0xda, 0x2a, 0x9e, 0xc3, 0xe9, 0x9e, 0x40, 0xc2, 0x73, 0xca, 0x01, 0x51,
        0xfc, 0xa9, 0x1c, 0x8b,
    ],
    // Личный адрес вывода из фонда testnet — кошелёк пользователя testarturwolet (J-113).
    fund_owner: [
        0xa9, 0xe0, 0x11, 0x35, 0xb7, 0xb4, 0x5f, 0xfe, 0x96, 0x1c, 0xe7, 0x0f, 0x25, 0xa0, 0x5e, 0x40, 0x15, 0xba, 0x45, 0x84, 0x6d, 0x9d, 0xf0, 0xb9, 0x13, 0x61, 0xbc, 0xb9,
        0xe7, 0x1f, 0x42, 0xf0,
    ],
    ..MAINNET
};

/// Сложность RandomX в regtest с флагом узла `--pow`: блок за доли секунды, но с настоящей работой.
pub const REGTEST_POW_DIFFICULTY: u128 = 16;

pub const REGTEST: Params = Params {
    launch_gifts: &[],
    genesis_secret: [0; 32],
    name: "regtest",
    // Настоящий фонд — только в mainnet (J-146); здесь адрес без ключа.
    fund_address: NO_FUND,
    fund_owner: NO_FUND_OWNER,
    // Записанные эталоны (`golden_state_root`) сняты с этим числом.
    coinbase_maturity: 100,
    seed_peers: &[],
    initial_difficulty: [1_200_000, 12_000_000_000],
    // Проверки на одном компьютере сами выбирают, когда есть блок; мини-блоки проверяются отдельно.
    light_blocks: false,
    chain_id: 3,
    vote_window: 144,
    vote_threshold: 108,
    vote_lock_in_windows: 1,
    deployments: TEST_VOTE,
    check_pow: false,
    genesis_time: 1_700_000_000,
    wallet_coin_type: 1,
    bridge_confirmations: 3,
    ..MAINNET
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mainnet_matches_spec() {
        assert_eq!(MAINNET.blocks_per_year(), 262_800);
        // SPEC 4.5: рынок — залог 10 NXC, не больше 300; 500 байт; 2 предложения; 2 и 7 суток.
        for p in [&MAINNET, &TESTNET, &REGTEST] {
            assert!(p.market_bond <= p.market_bond_max && p.market_bond_max == 300 * COIN);
        }
        assert_eq!((MAINNET.market_bond, TESTNET.market_bond), (10 * COIN, 10 * COIN));
        assert_eq!((MAINNET.market_text_bytes, MAINNET.market_offers_per_wallet), (500, 2));
        assert_eq!((MAINNET.market_offer_blocks, MAINNET.market_deal_blocks), (2 * 720, 7 * 720));
        // SPEC 4.1: доли награды и комиссии не превышают 100%.
        let p = &MAINNET;
        assert!(p.reward_node_percent + p.reward_fund_percent + p.reward_unminted_percent < 100);
        assert!(p.fee_fund_low_percent.max(p.fee_fund_high_percent) + p.fee_miner_percent <= 100);
        assert!(p.fee_knee_bps < 10_000 && p.fee_rate_low_bps <= p.fee_rate_high_bps);
        assert_eq!(p.min_fee, 10_000);
        // SPEC 12.3: 90% окна.
        assert_eq!(MAINNET.vote_threshold * 10, MAINNET.vote_window * 9);
        // SPEC 12.6: 75% в тестовых сетях.
        assert_eq!(TESTNET.vote_threshold * 4, TESTNET.vote_window * 3);
        assert_eq!(REGTEST.vote_threshold * 4, REGTEST.vote_window * 3);
    }

    /// Защита от случайного запуска: назначить дату можно, только когда фонд — настоящий адрес
    /// и есть узел для первого подключения (docs/LAUNCH.md).
    #[test]
    fn mainnet_date_needs_fund_and_seeds() {
        let p = &MAINNET;
        if p.launch_time().is_some() {
            assert_ne!(p.genesis_secret, [0; 32], "дата назначена, а секрет начального блока не вписан");
            assert!(p.fund_address != NO_FUND && p.fund_owner != NO_FUND_OWNER, "адрес фонда — заглушка");
            assert!(p.fund_address != TESTNET.fund_address && p.fund_owner != TESTNET.fund_owner, "адрес фонда — от тестовой сети");
            assert!(!p.seed_peers.is_empty(), "нет узлов для первого подключения");
        } else {
            assert!(!p.launched(LAUNCH_NOT_SET - 1));
        }
        assert!(!TESTNET.launched(TESTNET.genesis_time - 1) && TESTNET.launched(TESTNET.genesis_time) && REGTEST.launched(1_700_000_000));
    }

    /// Список подарков: не длиннее обещанного и без повторов — иначе один получил бы дважды (J-153).
    #[test]
    fn launch_gifts_are_unique_and_bounded() {
        let l = MAINNET.launch_gifts;
        assert!(l.len() <= LAUNCH_GIFT_MAX + RAFFLE_PRIZES.len() && l.iter().enumerate().all(|(i, k)| l[..i].iter().all(|x| x.0 != k.0)));
        let prizes = RAFFLE_PRIZES.iter().sum::<u64>();
        assert!(l.iter().map(|x| x.1).sum::<u64>() <= 50_000 * COIN + prizes && l.iter().all(|x| x.1 > 0));
        assert_eq!(prizes, 17_500 * COIN);
        assert!(TESTNET.launch_gifts.is_empty());
        assert_eq!(LAUNCH_GIFT * LAUNCH_GIFT_MAX as u64, 50_000 * COIN, "0.1% лимита монет");
    }

    /// Неделя теста проверяет правила настоящей сети, а не похожие (J-143).
    #[test]
    fn testnet_rules_are_mainnet_rules() {
        let (t, m) = (&TESTNET, &MAINNET);
        assert!(!t.fixed_difficulty && t.genesis_funds.is_empty());
        assert_eq!((t.coinbase_maturity, t.lock_margin_secs, t.bridge_confirmations), (m.coinbase_maturity, m.lock_margin_secs, m.bridge_confirmations));
        assert_eq!(m.coinbase_maturity, 10, "решение пользователя, J-148");
        assert!(m.light_blocks && t.light_blocks);
        assert_eq!((t.light_difficulty, t.light_gap_secs, t.light_surcharge), (m.light_difficulty, m.light_gap_secs, m.light_surcharge));
        assert_ne!(t.chain_id, TRIAL.chain_id, "прежние переводы здесь не действуют");
    }

    #[test]
    fn chain_ids_differ() {
        assert_ne!(MAINNET.chain_id, TESTNET.chain_id);
        assert_ne!(MAINNET.chain_id, REGTEST.chain_id);
        assert_ne!(TESTNET.chain_id, REGTEST.chain_id);
    }
}
