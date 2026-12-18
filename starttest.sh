#!/usr/bin/env bash
# starttest.sh — запускает все проверки Cynix, которые можно запустить сейчас.
#
#   ./starttest.sh            — запустить всё, что ещё не прошло (параллельно)
#   ./starttest.sh 1.5 1.7    — перезапустить только эти проверки
#   ./starttest.sh список     — показать результаты, ничего не запуская
#   ./starttest.sh заново     — стереть результаты и запустить всё с нуля
#
# Результаты: results/ch-results.txt (одна строка на проверку), полный вывод —
# results/logs/<номер>.log. Пройденная проверка при следующем запуске пропускается,
# если код не менялся. Изменили код — проверки перезапустятся сами.
# Остановили (Ctrl+C) — готовые результаты останутся, остальные запустятся в следующий раз.

set -u
cd "$(dirname "$(readlink -f "$0")")" || exit 1

RES_DIR=results
RES=$RES_DIR/ch-results.txt
LOGS=$RES_DIR/logs
LOCK=$RES_DIR/.lock
SIM=target/release/nxc-sim

# номер | этап | название | команда (SIM … — сценарий симулятора)
CHECKS=(
  "0.1|Код|Тесты правил консенсуса|cargo test --workspace"
  "0.2|Код|Clippy без предупреждений|cargo clippy --workspace --all-targets -- -D warnings"
  "П.1|Сделано раньше|Эмиссия по годам до лимита|SIM emission"
  "П.2|Сделано раньше|Сложность LWMA: аренда, уход, старт, прыгающие майнеры|SIM difficulty"
  "П.3|Сделано раньше|Ложные метки времени|SIM timestamps"
  "П.4|Сделано раньше|Уход майнеров одного алгоритма, запасной выход|SIM fallback"
  "П.5|Сделано раньше|Атака на запасной выход|SIM fallback-attack"
  "П.6|Сделано раньше|Вес цепи: приватная ветка против честной|SIM chainwork"
  "П.7|Сделано раньше|Монеты, комиссии и фонд на 60 лет|SIM supply"
  "1.5|Этап 1|Эгоистичный майнинг|SIM selfish"
  "1.7|Этап 1|Голосование в живой модели (mainnet)|SIM voting"
  "1.7т|Этап 1|Голосование в живой модели (testnet, 75%)|SIM voting testnet"
  "1.8|Этап 1|Залог и пул узлов|SIM nodes"
  "2.0|Этап 2|Тесты блоков, транзакций, мемпула, состояния|cargo test -q --release -p nxc-crypto -p nxc-state -p nxc-chain"
  "2.1|Этап 2|Переполненные блоки и спам|SIM blocks"
  "2.2|Этап 2|Рост состояния и истории|SIM state-growth"
  "2.3|Этап 2|Время проверки самого тяжёлого блока|SIM verify-time"
  "2.4|Этап 2|Реорганизации 1/10/100/101, двойная трата|cargo test -q --release -p nxc-chain --test chain reorg"
  "2.5|Этап 2|Созревание награды 100 блоков|cargo test -q --release -p nxc-chain --test chain matur"
  "2.6|Этап 2|Одинаковый state_root на всех платформах|bash scripts/platforms.sh"
  "2.7|Этап 2|Fuzzing: случайные и испорченные данные|SIM fuzz"
  "3.1|Этап 3|Распространение блоков, потери в гонке (модель сети)|SIM propagation"
  "3.2|Этап 3|Синхронизация с нуля: трафик и время|SIM sync"
  "3.3|Этап 3|Разрыв сети на 1–12 часов (настоящие цепи)|SIM partition"
  "3.4|Этап 3|Eclipse: узел окружён чужими пирами|SIM eclipse"
  "3.5|Этап 3|Проверка хранения: честные, ленивые, обманщики|SIM storage-proof"
  "3.6|Этап 3|Нагрузка: полные блоки подряд|SIM load"
  "3.7|Этап 3|Спам сообщениями: ограничение частоты|SIM spam-messages"
  "3.8|Этап 3|Настоящие узлы и кошелёк: цепочка, 3 пира, смена ветки, перезапуск, PoW, перевод, реестр узлов, майнер|bash scripts/nodes_local.sh"
  "4.1|Этап 4|Тестовая сеть 3 суток на настоящих цепях|SIM testnet"
  "4.2|Этап 4|Обновления: новый формат блока, запрет отката версии|SIM upgrade"
  "4.3|Этап 4|Аудит: автоматическая часть|bash scripts/audit.sh"
)

# Ещё нельзя запустить: нет кода. Список из docs/TEST_PLAN.md.
WAITING=(
  "Tor|Узел через Tor — проверен вручную через сервер, J-035|нужен второй компьютер с .onion"
  "Люди|Публичный testnet с внешними майнерами на недели, независимый аудит кода|делается людьми перед запуском"
)

pad() { printf '%s%*s' "$1" $(($2 > ${#1} ? $2 - ${#1} : 0)) ""; } # ширина в буквах, а не в байтах

field() { local IFS='|'; read -r -a f <<<"$1"; echo "${f[$2]}"; }

# Отпечаток кода: если код изменился, старые результаты считаются устаревшими.
fingerprint() {
  find crates -type f \( -name '*.rs' -o -name Cargo.toml \) | LC_ALL=C sort | xargs cat Cargo.toml Cargo.lock 2>/dev/null \
    | sha256sum | cut -c1-12
}

status_of() { # номер → ПРОШЛО / ОШИБКА / пусто; только для текущего кода
  [[ -f $RES ]] || return 0
  awk -F' \\| ' -v id="$1" -v fp="$FP" '$1 == id && $7 == fp { print $4 }' "$RES" | tail -1
}

record() { # номер этап название статус время итог
  mkdir -p "$RES_DIR"
  (
    flock 9
    if [[ -f $RES ]]; then
      awk -F' \\| ' -v id="$1" '$1 != id' "$RES" >"$RES.tmp" && mv "$RES.tmp" "$RES"
    fi
    if ! grep -q '^#' "$RES" 2>/dev/null; then
      {
        echo "# Результаты ./starttest.sh — одна строка на проверку. Полный вывод: results/logs/<номер>.log"
        echo "# номер | этап | название | результат | время | когда | код | итог"
        cat "$RES" 2>/dev/null
      } >"$RES.tmp" && mv "$RES.tmp" "$RES"
    fi
    printf '%s | %s | %s | %s | %s | %s | %s | %s\n' "$1" "$2" "$3" "$4" "$5" "$(date '+%Y-%m-%d %H:%M')" "$FP" "$6" >>"$RES"
  ) 9>"$LOCK"
}

summary_of() { # номер команда лог код_выхода → одна строка итога
  local cmd=$2 log=$3 code=$4 s
  if ((code != 0)); then
    s=$(grep -m1 -E 'panicked|^error|FAILED|warning:' "$log")
    [[ -n $s ]] || s=$(grep -v '^\s*$' "$log" | tail -1)
    echo "упало: ${s:0:300}"
    return
  fi
  case $cmd in
    "cargo test"*)
      awk '/^test result: ok/ { n += $4 } END { printf "все тесты прошли: %d\n", n }' "$log" ;;
    "cargo clippy"*)
      echo "предупреждений нет" ;;
    *)
      s=$(grep '^ИТОГ:' "$log" | sed 's/^ИТОГ: *//' | awk 'BEGIN { ORS = "" } NR > 1 { print " / " } { print }')
      echo "${s:-готово, таблица в results/logs/$1.log}" ;;
  esac
}

run_check() { # строка из CHECKS
  local id stage name cmd log t0 t1 code ms
  id=$(field "$1" 0) stage=$(field "$1" 1) name=$(field "$1" 2) cmd=$(field "$1" 3)
  log=$LOGS/$id.log
  echo "  ▶ $id  $name"
  t0=$(date +%s%N)
  if [[ $cmd == SIM\ * ]]; then
    # shellcheck disable=SC2086
    "$SIM" ${cmd#SIM } >"$log" 2>&1
  else
    bash -c "$cmd" >"$log" 2>&1
  fi
  code=$?
  t1=$(date +%s%N)
  ms=$(((t1 - t0) / 1000000))
  local time="$((ms / 1000)).$((ms % 1000 / 100)) с"
  local s
  s=$(summary_of "$id" "$cmd" "$log" "$code" | tr '|' '/')
  if ((code == 0)); then
    record "$id" "$stage" "$name" "ПРОШЛО" "$time" "$s"
    echo "  ✔ $id  $name — $time"
  else
    record "$id" "$stage" "$name" "ОШИБКА" "$time" "$s"
    echo "  ✘ $id  $name — ОШИБКА, смотрите $log"
  fi
}

show() {
  echo
  echo "== Результаты ($RES) =="
  local line id st
  for line in "${CHECKS[@]}"; do
    id=$(field "$line" 0)
    st=$(status_of "$id")
    printf '  %s %s %s\n' "$(pad "$id" 5)" "$(pad "${st:-не было}" 8)" "$(field "$line" 2)"
  done
  echo
  echo "== Ещё нельзя запустить: нет кода =="
  for line in "${WAITING[@]}"; do
    printf '  %s — %s (%s)\n' "$(field "$line" 0)" "$(field "$line" 1)" "$(field "$line" 2)"
  done
  if [[ -f $RES ]]; then
    echo
    echo "Итоги каждой проверки — в $RES"
  fi
}

FP=$(fingerprint)

case "${1:-}" in
  список | list | -l)
    show
    exit 0 ;;
  заново | reset | --reset)
    rm -f "$RES" "$LOGS"/*.log
    echo "Результаты стёрты, запускаю всё заново."
    shift ;;
esac
mkdir -p "$LOGS"

# Что запускать: перечисленные номера (всегда) или всё, что не прошло на текущем коде.
TODO=()
if (($# > 0)); then
  for want in "$@"; do
    found=0
    for line in "${CHECKS[@]}"; do
      if [[ $(field "$line" 0) == "$want" ]]; then TODO+=("$line"); found=1; fi
    done
    ((found)) || echo "Нет проверки с номером $want — смотрите ./starttest.sh список"
  done
else
  for line in "${CHECKS[@]}"; do
    if [[ $(status_of "$(field "$line" 0)") == "ПРОШЛО" ]]; then
      echo "  ✔ $(field "$line" 0)  $(field "$line" 2) — уже прошла, пропускаю"
    else
      TODO+=("$line")
    fi
  done
fi

if ((${#TODO[@]} == 0)); then
  echo "Запускать нечего: всё уже прошло на текущем коде."
  show
  exit 0
fi

# Симулятор собираем один раз до запуска, чтобы проверки не ждали друг друга.
if printf '%s\n' "${TODO[@]}" | grep -q '|SIM '; then
  echo "Собираю симулятор…"
  if ! cargo build --release -q -p nxc-sim; then
    echo "Симулятор не собрался — проверки симулятора не запущены."
    exit 1
  fi
fi

trap 'echo; echo "Остановлено. Готовые результаты сохранены в $RES, остальные запустятся в следующий раз."; kill 0' INT TERM

echo "Запускаю ${#TODO[@]} проверок одновременно…"
for line in "${TODO[@]}"; do
  run_check "$line" &
done
wait
trap - INT TERM

show
failed=$(awk -F' \\| ' -v fp="$FP" '$7 == fp && $4 == "ОШИБКА"' "$RES" | wc -l)
if ((failed > 0)); then
  echo "Не прошло: $failed. Они запустятся снова при следующем ./starttest.sh."
  exit 1
fi
