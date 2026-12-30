#!/usr/bin/env bash
# Держит папку сборки target не больше 1 ГБ (J-157). Запускать после сборок и проверок:
#   ./scripts/clean_target.sh [предел в МБ, по умолчанию 1000]
# Удаляет только то, что cargo соберёт заново, и только пока предел превышен.
# Готовые программы (target/release/nxc-*, cynix*) остаются. Цена: следующая сборка идёт с нуля.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."
MAX=${1:-1000}
size() { du -sm target 2>/dev/null | cut -f1; }
[ -d target ] || exit 0
if pgrep -x cargo >/dev/null || pgrep -x rustc >/dev/null; then echo "идёт сборка — target не трогаю"; exit 0; fi
was=$(size)
# Порядок: чужие системы, проверочная сборка, заготовки готовых программ.
for d in target/*-*-* target/debug target/release/{incremental,deps,build,.fingerprint}; do
  [ "$(size)" -gt "$MAX" ] || break
  rm -rf "$d"
done
echo "target: было $was МБ, стало $(size) МБ (предел $MAX)"
