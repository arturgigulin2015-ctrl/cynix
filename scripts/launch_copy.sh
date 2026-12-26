#!/usr/bin/env bash
# Копия кода, где основной сети назначены дата и секрет начального блока (J-150, J-152). Сам проект не меняется,
# поэтому секрет не попадёт в git раньше времени.
#   ./scripts/launch_copy.sh ПАПКА trial  — пробная сеть у себя: началась 10 минут назад, секрет случайный
#   ./scripts/launch_copy.sh ПАПКА real   — настоящие числа из docs/tasks/launch_private.md (папку никому не отдавать)
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."
TO="${1:?папка}"; KIND="${2:?trial или real}"
mkdir -p "$TO"; chmod 700 "$TO"
git ls-files -z --cached --others --exclude-standard | rsync -a --from0 --files-from=- ./ "$TO/"
[ -e "$TO/crates/cynix-app/node_modules" ] || ln -s "$PWD/crates/cynix-app/node_modules" "$TO/crates/cynix-app/node_modules"
python3 - "$TO/crates/nxc-consensus/src/params.rs" "$KIND" <<'PY'
import re, secrets, sys, time
path, kind = sys.argv[1:]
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
s = open(path).read()
for old, new in (("    genesis_time: LAUNCH_NOT_SET,", f"    genesis_time: {when},"),
                 ("    genesis_secret: [0; 32], // вписывается", f"    genesis_secret: [{key}], // вписывается")):
    if s.count(old) != 1:
        sys.exit("не нашёл место в params.rs: " + old)
    s = s.replace(old, new)
open(path, "w").write(s)
PY
echo "готово: $TO ($KIND)"
