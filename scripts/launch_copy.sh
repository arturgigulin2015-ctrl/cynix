#!/usr/bin/env bash
# Копия кода, где основной сети назначены дата и секрет начального блока (J-150, J-152). Сам проект не меняется,
# поэтому секрет не попадёт в git раньше времени.
#   ./scripts/launch_copy.sh ПАПКА trial  …  — пробная сеть у себя: началась 10 минут назад, секрет случайный
#   ./scripts/launch_copy.sh ПАПКА real gifts.txt raffle.txt — настоящие числа из docs/tasks/launch_private.md (папку никому не отдавать)
# Третий аргумент — файл с записавшимися на подарок (SPEC 3.8, пишет шлюз `--gifts`); «none» — сборка без списка.
# Четвёртый — файл розыгрыша (SPEC 3.9, пишет шлюз `--raffle`) или «none».
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."
TO="${1:?папка}"; KIND="${2:?trial или real}"; GIFTS="${3:?файл списка подарков или none}"; RAFFLE="${4:?файл розыгрыша или none}"
mkdir -p "$TO"; chmod 700 "$TO"
git ls-files -z --cached --others --exclude-standard | rsync -a --from0 --files-from=- ./ "$TO/"
[ -e "$TO/crates/cynix-app/node_modules" ] || ln -s "$PWD/crates/cynix-app/node_modules" "$TO/crates/cynix-app/node_modules"
python3 - "$TO/crates/nxc-consensus/src/params.rs" "$KIND" "$GIFTS" "$RAFFLE" <<'PY'
import re, secrets, sys, time
path, kind, gifts, raffle = sys.argv[1:]
if kind == "real":
    note = open("docs/tasks/launch_private.md").read()
    when = re.search(r"genesis_time` = ([\d_]+)", note)[1]
    key = re.search(r"genesis_secret` = \[([^\]]+)\]", note)[1]
elif kind == "trial":
    when, key = str(int(time.time()) - 600), ", ".join(hex(b) for b in secrets.token_bytes(32))
else:
    sys.exit("trial или real")
if len(key.split(",")) != 32:
    sys.exit("секрет — не 32 байта")
# Адрес bech32m → 32 байта ключа; контрольную сумму шлюз проверил, программа проверит ещё раз тестом ниже.
def key_of(a):
    v = ["qpzry9x8gf2tvdw0s3jn54khce6mua7l".index(c) for c in a.lower()[2:-6]]
    n = 0
    for x in v:
        n = n << 5 | x
    return (n >> (len(v) * 5 - 256)).to_bytes(32, "big")
main = [] if gifts == "none" else [l.split()[0] for l in open(gifts) if l.strip()]
if len(set(main)) != len(main) or len(main) > 100:
    sys.exit("в списке подарков повторы или больше 100 мест")
# Подарок — 500 NXC; призёр розыгрыша может быть и в списке подарков: суммы складываются.
COIN = 100_000_000
total = {a.upper(): 500 * COIN for a in main}
if raffle != "none":
    # Строки: «адрес основной сети, записано, место (0 — без приза), приз» — всё в атомах.
    lines = [l.split() for l in open(raffle) if l.strip()]
    wins = sorted((int(l[2]), l[0].upper(), int(l[3])) for l in lines if int(l[2]))
    if [(w[0], w[2]) for w in wins] != [(1, 10_000 * COIN), (2, 5_000 * COIN), (3, 2_500 * COIN)][:min(3, len(lines))]:
        sys.exit("в файле розыгрыша неверные места или призы")
    for _, a, prize in wins:
        total[a] = total.get(a, 0) + prize
        print(f"приз {prize // COIN} NXC: {a}")
rows = "".join(f"\n        ([{', '.join(map(str, key_of(a)))}], {n}), // {a}" for a, n in total.items())
s = open(path).read()
for old, new in (("    genesis_time: LAUNCH_NOT_SET,", f"    genesis_time: {when},"),
                 ("    genesis_secret: [0; 32], // вписывается", f"    genesis_secret: [{key}], // вписывается"),
                 ("    launch_gifts: &[], // вписывается", f"    launch_gifts: &[{rows}\n    ], // вписывается")):
    if s.count(old) != 1:
        sys.exit("не нашёл место в params.rs: " + old)
    s = s.replace(old, new)
open(path, "w").write(s)
PY
echo "готово: $TO ($KIND), подарков: $([ "$GIFTS" = none ] && echo 0 || grep -c . "$GIFTS")"
