#!/usr/bin/env bash
# Копия кода, где основной сети назначены дата и секрет начального блока (J-150, J-152). Сам проект не меняется,
# поэтому секрет не попадёт в git раньше времени.
#   ./scripts/launch_copy.sh ПАПКА trial  — пробная сеть у себя: началась 10 минут назад, секрет случайный
#   ./scripts/launch_copy.sh ПАПКА real   — настоящие числа из docs/tasks/launch_private.md (папку никому не отдавать)
# Третий аргумент — файл с записавшимися на подарок (SPEC 3.8, пишет шлюз `--gifts`); «none» — сборка без списка.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."
TO="${1:?папка}"; KIND="${2:?trial или real}"; GIFTS="${3:?файл списка подарков или none}"
mkdir -p "$TO"; chmod 700 "$TO"
git ls-files -z --cached --others --exclude-standard | rsync -a --from0 --files-from=- ./ "$TO/"
[ -e "$TO/crates/cynix-app/node_modules" ] || ln -s "$PWD/crates/cynix-app/node_modules" "$TO/crates/cynix-app/node_modules"
python3 - "$TO/crates/nxc-consensus/src/params.rs" "$KIND" "$GIFTS" <<'PY'
import re, secrets, sys, time
path, kind, gifts = sys.argv[1:]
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
rows = "".join(f"\n        [{', '.join(map(str, key_of(a)))}], // {a}" for a in main)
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
