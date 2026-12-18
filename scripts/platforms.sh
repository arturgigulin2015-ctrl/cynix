#!/usr/bin/env bash
# Одинаковый результат на всех платформах (TEST_PLAN, этап 2, п. 6).
# Тест golden_state_root прогоняет один и тот же сценарий и сравнивает state_root
# с записанным значением. Здесь он запускается на всех платформах, которые доступны
# на этом компьютере; для остальных пишется, чего не хватает.
set -u
cd "$(dirname "$(readlink -f "$0")")/.." || exit 1

ran=() ; missing=() ; failed=0

run_golden() { # название, затем аргументы cargo
  local name=$1; shift
  if cargo test -q --release -p nxc-chain --test chain golden_state_root "$@" 2>&1 | tail -3 | grep -q "1 passed"; then
    ran+=("$name: совпал"); echo "$name — state_root совпал"
  else
    ran+=("$name: НЕ СОВПАЛ"); failed=1; echo "$name — state_root НЕ совпал"
  fi
}

installed() { rustup target list --installed 2>/dev/null | grep -qx "$1"; }

run_golden "$(uname -m) $(uname -s) (этот компьютер)"

# 32-битный Linux: другая разрядность usize — ловит ошибки приведения типов.
if installed i686-unknown-linux-gnu && [[ -d /usr/lib32 || -d /usr/lib/i386-linux-gnu ]]; then
  run_golden "i686 Linux (32 бита)" --target i686-unknown-linux-gnu
else
  missing+=("32 бита: rustup target add i686-unknown-linux-gnu и пакет gcc-multilib")
fi

# ARM (телефоны, Raspberry Pi): нужен кросс-компилятор и эмулятор qemu.
if installed aarch64-unknown-linux-gnu && command -v qemu-aarch64 >/dev/null && command -v aarch64-linux-gnu-gcc >/dev/null; then
  CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
  CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER="qemu-aarch64 -L /usr/aarch64-linux-gnu" \
    run_golden "aarch64 Linux (ARM)" --target aarch64-unknown-linux-gnu
else
  missing+=("ARM: rustup target add aarch64-unknown-linux-gnu, пакеты gcc-aarch64-linux-gnu и qemu-user")
fi

# Windows: запуск нужен wine и mingw; без них — хотя бы проверка, что код собирается.
if installed x86_64-pc-windows-gnu; then
  if command -v wine >/dev/null && command -v x86_64-w64-mingw32-gcc >/dev/null; then
    CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine run_golden "Windows x86_64" --target x86_64-pc-windows-gnu
  elif cargo check -q --release -p nxc-chain --tests --target x86_64-pc-windows-gnu 2>/dev/null; then
    ran+=("Windows: код собирается, запустить нечем")
    missing+=("Windows: пакеты wine и mingw-w64, чтобы запустить тест")
    echo "Windows — код собирается (запуск: нужны wine и mingw-w64)"
  else
    ran+=("Windows: НЕ СОБИРАЕТСЯ"); failed=1
  fi
else
  missing+=("Windows: rustup target add x86_64-pc-windows-gnu, пакеты wine и mingw-w64")
fi

join() { local IFS=';'; echo "$*" | sed 's/;/; /g'; }
echo
echo "ИТОГ: $(join "${ran[@]}")."
if ((${#missing[@]} > 0)); then
  echo "ИТОГ: не проверено — $(join "${missing[@]}")."
fi
exit $failed
