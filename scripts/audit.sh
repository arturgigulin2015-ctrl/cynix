#!/usr/bin/env bash
# Автоматическая часть аудита перед запуском (TEST_PLAN, этап 4, п. 3).
# Независимый аудит людьми это не заменяет — только собирает то, что проверяется машиной.
set -u
cd "$(dirname "$(readlink -f "$0")")/.." || exit 1
bad=0

# 1. Небезопасный код запрещён во всём workspace.
if grep -q 'unsafe_code = "forbid"' Cargo.toml; then unsafe_ok="запрещён"; else unsafe_ok="НЕ запрещён"; bad=1; fi

# 2. Дробные числа в консенсусе запрещены линтом.
if grep -q 'float_arithmetic = "deny"' Cargo.toml; then float_ok="запрещены"; else float_ok="НЕ запрещены"; bad=1; fi

# 3. Паники в коде правил (не в тестах): unwrap/expect/panic!/unreachable!.
panics=0
for f in crates/nxc-consensus/src/*.rs crates/nxc-state/src/*.rs crates/nxc-chain/src/*.rs crates/nxc-p2p/src/*.rs crates/nxc-crypto/src/*.rs; do
  n=$(awk '/#\[cfg\(test\)\]/{exit} /\.unwrap\(\)|\.expect\(|panic!|unreachable!/{c++} END{print c+0}' "$f")
  panics=$((panics + n))
  if ((n > 0)); then echo "  $f: $n мест, где программа может остановиться"; fi
done

# 4. Внешние зависимости.
deps=$(cargo tree -e normal --prefix none -p nxc-crypto 2>/dev/null | sort -u | grep -vc '^nxc-')

# 5. Известные уязвимости в зависимостях (если установлен cargo-audit).
if cargo audit --version >/dev/null 2>&1; then
  if cargo audit -q >/dev/null 2>&1; then vuln="известных уязвимостей нет"; else vuln="ЕСТЬ уязвимости — cargo audit"; bad=1; fi
else
  vuln="не проверено: установите cargo install cargo-audit"
fi

echo "Небезопасный код: $unsafe_ok. Дробные числа: $float_ok."
echo "Мест, где код правил может остановиться (unwrap/expect/panic): $panics — каждое должно быть обосновано."
echo "Внешних библиотек (вместе с вложенными): $deps."
echo
echo "ИТОГ: unsafe $unsafe_ok, float $float_ok; мест остановки в коде правил: $panics; внешних библиотек: $deps; $vuln."
echo "ИТОГ: независимый аудит кода консенсуса и криптографии людьми — обязателен перед запуском, автоматически не делается."
exit $bad
