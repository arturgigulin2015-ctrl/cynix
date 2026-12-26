#!/usr/bin/env bash
# Настоящие узлы nxc-node по TCP на этом компьютере (J-034, J-037, J-038).
# 1) Цепочка A → B → C: майнер A, B качает у A, C — только через B.
# 2) Скачивание у трёх пиров сразу против одного, сверка хешей.
# 3) Смена ветки: узел, ушедший на свою короткую ветку, переходит на более тяжёлую.
# 4) Перезапуск: цепь восстанавливается с диска, испорченный хвост файла отбрасывается.
# 5) Настоящая работа RandomX и KawPoW: майнер находит блоки, второй узел проверяет работу.
# 6) Кошелёк: награда майнера на кошелёк A, перевод A → B, B видит деньги.
# 7) Реестр узлов: регистрация с залогом, узел сам отвечает на проверку хранения, выплата за эпоху.
# 8) Майнер nxc-miner: шаблон от узла, все ядра, настоящая работа, узел принимает блоки. Кошелёк зашифрован.
# 9) Мост nxc-stratum для видеокарт: майнер по протоколу kawpowminer ← мост ← узел.
# 10) Режим команд --app (J-050): кошелёк, майнер и узел отвечают на команды окна строками JSON.
set -u
cd "$(dirname "$(readlink -f "$0")")/.." || exit 1
cargo build -q --release -p nxc-node -p nxc-wallet -p nxc-miner || exit 1
N=target/release/nxc-node
W=target/release/nxc-wallet
export NXC_WALLET_PASSWORD=test-password-123 # кошельки зашифрованы (J-045)
T=$(mktemp -d)
trap 'kill $(jobs -p) 2>/dev/null; [[ -n "${KEEP:-}" ]] || rm -rf "$T"' EXIT
fail=0
last_h() { grep -o 'высота [0-9]*$' "$1" | tail -1 | grep -o '[0-9]*'; }

# --- 1. Цепочка A → B → C ---
$N --listen 127.0.0.1:19411 --mine --mine-every-ms 3 --dev-clock --quit-after-secs 14 >"$T/a" 2>&1 &
sleep 3
$N --peer 127.0.0.1:19411 --listen 127.0.0.1:19412 --dev-clock --quit-after-secs 11 >"$T/b" 2>&1 &
sleep 1
$N --peer 127.0.0.1:19412 --dev-clock --quit-after-secs 9 >"$T/c" 2>&1
wait
a=$(last_h "$T/a"); c=$(last_h "$T/c")
if [[ -n "$a" && -n "$c" ]] && ((c * 100 >= a * 85)); then
  echo "ИТОГ 1: цепочка A → B → C работает: майнер A дошёл до $a, C (только через B, остановлен на 1 с раньше) — до $c ($((c * 100 / a))%)."
else
  echo "ИТОГ 1: цепочка НЕ работает (A ${a:-?}, C ${c:-?})"; fail=1
fi

# --- общая цепь 3000 блоков для пунктов 2–3 ---
$N --data "$T/s1" --mine --mine-every-ms 1 --dev-clock --exit-at-height 3000 >"$T/mk" 2>&1
base=$(grep -o 'достигнута высота [0-9]*' "$T/mk" | grep -o '[0-9]*$')
cp -r "$T/s1" "$T/s2"; cp -r "$T/s1" "$T/s3"
cp -r "$T/s1" "$T/d"
srv=()
for i in 1 2 3; do
  $N --data "$T/s$i" --listen 127.0.0.1:1942$i --dev-clock --quit-after-secs 40 >"$T/srv$i" 2>&1 &
  srv+=($!)
done
sleep 1

# --- 2. Один пир против трёх ---
$N --peer 127.0.0.1:19421 --dev-clock --exit-at-height "$base" --quit-after-secs 20 >"$T/one" 2>&1
$N --peer 127.0.0.1:19421 --peer 127.0.0.1:19422 --peer 127.0.0.1:19423 --dev-clock --exit-at-height "$base" --quit-after-secs 20 >"$T/three" 2>&1
one=$(grep -o 'достигнута высота [0-9]* за [0-9]*' "$T/one" | grep -o '[0-9]*$')
three=$(grep -o 'достигнута высота [0-9]* за [0-9]*' "$T/three" | grep -o '[0-9]*$')
senders=$(grep 'блоков от пиров' "$T/three" | head -1 | grep -o '127.0.0.1:[0-9]*: [0-9]*' | wc -l)
grep 'блоков от пиров' "$T/three" | head -1 | sed 's/^\[[0-9]*\] /  /'
if [[ -n "$one" && -n "$three" ]] && ((senders >= 2)); then
  echo "ИТОГ 2: $base блоков с нуля: у одного пира $one мс, у трёх сразу $three мс; куски отдавали $senders пира, хеши сверены."
else
  echo "ИТОГ 2: параллельная загрузка НЕ работает (один ${one:-?} мс, три ${three:-?} мс, отправителей $senders)"; fail=1
fi

# --- 3. Смена ветки после выключения ---
# D (копия общей цепи) майнит один свою ветку ~20 блоков; тем временем сеть (s1) уходит на ~200 вперёд.
kill "${srv[@]}" 2>/dev/null; wait "${srv[@]}" 2>/dev/null
$N --data "$T/d" --mine --mine-every-ms 20 --miner d --dev-clock --exit-at-height $((base + 20)) >/dev/null 2>&1
$N --data "$T/s1" --mine --mine-every-ms 1 --dev-clock --exit-at-height $((base + 200)) >"$T/mk2" 2>&1
top=$(grep -o 'достигнута высота [0-9]*' "$T/mk2" | grep -o '[0-9]*$')
$N --data "$T/s1" --listen 127.0.0.1:19421 --dev-clock --quit-after-secs 15 >/dev/null 2>&1 &
sleep 0.5
$N --data "$T/d" --peer 127.0.0.1:19421 --dev-clock --exit-at-height "$top" --quit-after-secs 12 >"$T/d2" 2>&1
grep 'с диска\|переключение' "$T/d2" | sed 's/^\[[0-9]*\] /  /'
if grep -q "достигнута высота $top" "$T/d2" && grep -q 'отменено обычных блоков: [1-9]' "$T/d2"; then
  echo "ИТОГ 3: узел со своей веткой после включения нашёл общий блок и перешёл на более тяжёлую ветку сети (высота $top)."
else
  echo "ИТОГ 3: узел НЕ перешёл на ветку сети (застрял)"; fail=1
fi

# --- 4. Перезапуск с диска ---
$N --data "$T/r" --mine --mine-every-ms 3 --dev-clock --quit-after-secs 4 >"$T/r1" 2>&1
h1=$(last_h "$T/r1")
# Имитация сбоя питания посреди записи: хеш следующего блока записан, сам блок — наполовину.
printf 'xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx' >>"$T/r/hashes.dat"
printf 'xxxxxxx' >>"$(ls "$T"/r/bodies/*.dat | tail -1)"
$N --data "$T/r" --dev-clock --quit-after-secs 1 >"$T/r2" 2>&1
h2=$(grep -o 'с диска: высота [0-9]*' "$T/r2" | grep -o '[0-9]*$')
# После сбоя узел продолжает писать: ещё блоки и снова перезапуск.
$N --data "$T/r" --mine --mine-every-ms 3 --dev-clock --quit-after-secs 2 >"$T/r3" 2>&1
h3=$(last_h "$T/r3")
$N --data "$T/r" --dev-clock --quit-after-secs 1 >"$T/r4" 2>&1
h4=$(grep -o 'с диска: высота [0-9]*' "$T/r4" | grep -o '[0-9]*$')
if [[ -n "${h1:-}" && "${h1}" == "${h2:-}" && -n "${h3:-}" && "${h3}" == "${h4:-}" ]] && grep -q 'хвост' "$T/r2"; then
  echo "ИТОГ 4: перезапуск: цепь высотой $h1 восстановлена с диска, испорченный хвост отброшен; после сбоя узел дописал до $h3 и снова поднялся."
else
  echo "ИТОГ 4: перезапуск НЕ восстановил цепь (было ${h1:-?}, стало ${h2:-?}; потом ${h3:-?} → ${h4:-?})"; fail=1
fi

# --- 5. Настоящая работа RandomX и KawPoW (J-041, J-042) ---
$N --pow --listen 127.0.0.1:19431 --mine --mine-every-ms 1 --dev-clock --quit-after-secs 14 >"$T/pa" 2>&1 &
sleep 5
$N --pow --peer 127.0.0.1:19431 --dev-clock --quit-after-secs 8 >"$T/pb" 2>&1
wait
rx=$(grep -c 'найден блок RandomX' "$T/pa"); kp=$(grep -c 'найден блок KawPoW' "$T/pa"); pb=$(last_h "$T/pb")
if ((rx >= 2 && kp >= 2)) && [[ -n "$pb" ]] && ((pb >= 4)) && ! grep -q 'невалидный' "$T/pb"; then
  echo "ИТОГ 5: настоящая работа: майнер нашёл $rx блоков RandomX и $kp KawPoW, второй узел проверил работу и дошёл до высоты $pb."
else
  echo "ИТОГ 5: майнинг НЕ работает (RandomX $rx, KawPoW $kp, второй узел ${pb:-?})"; fail=1
fi
# --- 6. Кошелёк (J-043) ---
$W new --net regtest --file "$T/wa" >/dev/null && $W new --net regtest --file "$T/wb" >/dev/null
wa=$($W address --net regtest --file "$T/wa"); wb=$($W address --net regtest --file "$T/wb")
$N --listen 127.0.0.1:19441 --mine --mine-every-ms 20 --miner "$wa" --dev-clock --quit-after-secs 12 >/dev/null 2>&1 &
sleep 5
sent=$($W send --net regtest --file "$T/wa" --node 127.0.0.1:19441 --to "$wb" --amount 5 2>&1)
sleep 1
bal=$($W balance --net regtest --file "$T/wb" --node 127.0.0.1:19441 2>&1 | grep -o 'Баланс: *[0-9 .]*' | grep -o '[0-9][0-9 .]*')
wait
if [[ "$bal" == "5.00000000 " || "$bal" == "5.00000000" ]]; then
  echo "ИТОГ 6: кошелёк: награда майнера пришла на кошелёк A, A перевёл 5 NXC, у B баланс $bal NXC."
else
  echo "ИТОГ 6: кошелёк НЕ работает (отправка: $sent; баланс B: ${bal:-?})"; fail=1
fi
# --- 7. Реестр узлов (J-044) ---
for x in ra rn rp; do $W new --net regtest --file "$T/$x" >/dev/null; done
ra=$($W address --net regtest --file "$T/ra"); rn=$($W address --net regtest --file "$T/rn"); rp=$($W address --net regtest --file "$T/rp")
# Ключ узла — адрес кошелька с залогом (J-107): узел отвечает на проверки ключом этого же кошелька.
# 20 мс на блок: на ответ даётся 5 блоков, а узел проверяет себя раз в 50 мс; при 8 мс он иногда не успевал (J-136).
$N --listen 127.0.0.1:19451 --mine --mine-every-ms 20 --miner "$ra" --node-key "$T/ra" --dev-clock --quit-after-secs 60 >"$T/reg" 2>&1 &
regpid=$!
for _ in $(seq 60); do $W balance --net regtest --file "$T/ra" --node 127.0.0.1:19451 2>/dev/null | grep -q 'Баланс: *[5-9] [0-9]\{3\}' && break; sleep 1; done
$W node-register --net regtest --file "$T/ra" --node 127.0.0.1:19451 --node-key "$ra" --payout "$rp" >/dev/null 2>&1
sleep 0.5
again=$($W node-register --net regtest --file "$T/ra" --node 127.0.0.1:19451 --node-key "$ra" --payout "$rp" 2>&1)
for _ in $(seq 60); do $W balance --net regtest --file "$T/rp" --node 127.0.0.1:19451 2>/dev/null | grep -q 'высота сети 1[5-9][0-9][0-9]' && break; sleep 1; done
paid=$($W balance --net regtest --file "$T/rp" --node 127.0.0.1:19451 2>&1 | grep -o 'Баланс: *[0-9 .]*' | grep -o '[0-9][0-9 .]*')
kill $regpid 2>/dev/null; wait $regpid 2>/dev/null
if grep -q 'проверку хранения эпохи 1 отправлен' "$T/reg" && [[ "${paid// /}" != "0.00000000" && -n "$paid" ]] && [[ "$again" == *AlreadyRegistered* ]]; then
  echo "ИТОГ 7: реестр узлов: узел зарегистрирован с залогом, сам ответил на проверку хранения, за эпоху выплачено $paid NXC; повторная регистрация отклонена."
else
  echo "ИТОГ 7: реестр узлов НЕ работает (выплата: ${paid:-?}; повтор: $again)"; fail=1
fi
# --- 8. Майнер на всех ядрах и зашифрованный кошелёк (J-045, J-046) ---
$W new --net regtest --file "$T/mw" >/dev/null
mw=$($W address --net regtest --file "$T/mw")
plain=$(grep -c "[a-z]\{4\} [a-z]\{4\}" "$T/mw")
wrong=$(NXC_WALLET_PASSWORD=wrong-password $W address --net regtest --file "$T/mw" 2>&1)
$N --pow --listen 127.0.0.1:19461 --dev-clock --quit-after-secs 14 >"$T/mn" 2>&1 &
sleep 1
target/release/nxc-miner --net regtest --node 127.0.0.1:19461 --address "$mw" --quit-after-secs 10 >"$T/mm" 2>&1
wait
got=$(grep -c 'получен блок' "$T/mn"); rate=$(grep -o 'итог: [0-9]* хеш/с' "$T/mm" | grep -o '[0-9]*')
if ((got >= 3)) && [[ "$plain" == 0 && "$wrong" == *"неверный пароль"* ]]; then
  echo "ИТОГ 8: майнер: ${rate:-?} хеш/с на всех ядрах, узел принял $got блоков; кошелёк зашифрован (слов в файле нет, чужой пароль не подходит)."
else
  echo "ИТОГ 8: майнер или шифрование НЕ работают (блоков $got, слов в файле $plain, чужой пароль: $wrong)"; fail=1
fi
# --- 9. Мост stratum для майнеров видеокарт (J-047) ---
$N --pow --listen 127.0.0.1:19471 --dev-clock --quit-after-secs 20 >"$T/sn" 2>&1 &
sleep 1
target/release/nxc-stratum --net regtest --node 127.0.0.1:19471 --address "$mw" --listen 127.0.0.1:19472 --quit-after-secs 17 >"$T/sb" 2>&1 &
sleep 1
target/release/nxc-miner --stratum 127.0.0.1:19472 --threads 4 --quit-after-secs 10 >"$T/sm" 2>&1
wait
sg=$(grep -c 'получен блок' "$T/sn"); acc=$(grep -c 'решение принято' "$T/sm")
if ((sg >= 3 && acc >= sg - 1)); then
  echo "ИТОГ 9: мост для видеокарт: майнер по протоколу kawpowminer получил задания, мост принял $acc решений, узел — $sg блоков KawPoW."
else
  echo "ИТОГ 9: мост stratum НЕ работает (решений $acc, блоков у узла $sg)"; fail=1
fi
# --- 10. Режим команд --app (J-050) ---
$W new --net regtest --file "$T/aa" >/dev/null && $W new --net regtest --file "$T/ab" >/dev/null
aa=$($W address --net regtest --file "$T/aa"); ab=$($W address --net regtest --file "$T/ab")
$N --listen 127.0.0.1:19481 --mine --mine-every-ms 20 --miner "$aa" --dev-clock --quit-after-secs 14 >/dev/null 2>&1 &
sleep 4
wout=$( { echo "#1 unlock $NXC_WALLET_PASSWORD"; echo "#2 send $ab 3"; echo "#3 send $ab 99999999"; echo "#4 balance"; } | env -u NXC_WALLET_PASSWORD $W --app --net regtest --file "$T/aa" --node 127.0.0.1:19481 2>&1)
sleep 1
bout=$( { echo "unlock $NXC_WALLET_PASSWORD"; echo "#9 balance"; } | $W --app --net regtest --file "$T/ab" --node 127.0.0.1:19481 2>&1)
nout=$( { sleep 2; echo "#1 status"; echo "#2 stop"; } | $N --peer 127.0.0.1:19481 --dev-clock --app 2>/dev/null)
wait
$N --pow --listen 127.0.0.1:19482 --dev-clock --quit-after-secs 14 >/dev/null 2>&1 &
sleep 1
mout=$( { echo "#1 start $aa 4"; sleep 8; echo "#2 stats"; echo "#3 stop"; echo "#4 stats"; } | target/release/nxc-miner --app --net regtest --node 127.0.0.1:19482 2>/dev/null)
wait
if [[ "$wout" == *'"id":2,"ok":true,"tx":'* && "$wout" == *'"id":3,"ok":false,"error":"not_enough_funds"'* && "$bout" == *'"id":9,"ok":true,"balance":300000000,'* ]] \
  && [[ "$nout" == *'"id":1,"ok":true,"network":"regtest","height":'* && "$nout" == *'"id":2,"ok":true}'* ]] \
  && [[ "$mout" =~ \"id\":2,\"ok\":true,\"running\":true,.*\"blocks_found\":[1-9] && "$mout" == *'"id":4,"ok":true,"running":false'* ]]; then
  echo "ИТОГ 10: режим команд: кошелёк перевёл 3 NXC и отклонил нехватку, у B 3 NXC; узел ответил статусом и остановился; майнер включился, нашёл блоки и выключился по командам."
else
  echo "ИТОГ 10: режим команд НЕ работает"; printf '%s\n' "$wout" "$bout" "$nout" "$mout"; fail=1
fi
if ((fail == 0)); then
  echo "ИТОГ: узлы по TCP: цепочка, загрузка у 3 пиров, смена ветки, перезапуск с диска, настоящая работа RandomX и KawPoW, кошелёк, реестр узлов, майнер, шифрование кошелька, мост для видеокарт, режим команд для приложения — всё работает."
else
  echo "ИТОГ: есть ошибки — см. ИТОГ 1–10 выше"
fi
exit $fail
