#!/usr/bin/env bash
# Готовые сборки: Linux x86_64, Linux ARM (aarch64), Windows x86_64 — J-078.
# Нужны: cargo-zigbuild и zig (pip install ziglang), цели rustup из списка ниже.
# ./scripts/release.sh [папка [windows|linux-x64|linux-arm64 …]] — без папки — dist/ (не в git), без списка все три.
# Чтобы выложить: папка — клон cynix-releases.
# Отдельно: scripts/build-windows.sh, build-linux-x64.sh, build-linux-arm64.sh.
# Собираются только программы для людей (не симулятор и не тесты). Библиотеки (crates) cargo
# скачивает один раз и компилирует под каждую систему сам — внутрь программ, людям качать нечего.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."
OUT=$(realpath -m "${1:-dist}")
shift || true
WANT=${*:-windows linux-x64 linux-arm64}
V=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
BINS="nxc-launcher nxc-node nxc-wallet nxc-miner nxc-stratum"
TMP=$(mktemp -d)
# Windows: RandomX написан на C++, его библиотеку надо подключить явно.
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C link-arg=-lc++"
build() {
  cargo zigbuild --release -p nxc-node -p nxc-wallet -p nxc-miner -p nxc-launcher --target "$1"
  # Внутри zip: Cynix/ — файл запуска, programs/ (отдельные программы и номер версии), лицензия.
  local d="$TMP/$4/Cynix"; mkdir -p "$d/programs"
  for b in $BINS; do cp "target/$2/release/$b$5" "$d/programs/"; done
  cp "target/$2/release/cynix$5" "$d/$3$5"; cp LICENSE "$d/LICENSE.txt"; echo "$V" > "$d/programs/version.txt"
  # Окно (Tauri) собирается только здесь же, на Linux x64: для Windows и ARM нужна их система.
  # Окну нужны WebKitGTK 4.1 и glibc 2.39 (Ubuntu 24.04+, Debian 13+): собирается на этой машине.
  # Ярлык в меню приложений окно создаёт само при первом запуске (J-129).
  if [ "$4" = "Linux-x64" ]; then
    cargo build --release -p cynix-app
    cp target/release/cynix-app "$d/programs/"
  fi
  mkdir -p "$OUT/$6"; rm -f "$OUT/$6/"*.zip
  (cd "$TMP/$4" && zip -qr "$OUT/$6/Cynix-$V-$4.zip" Cynix)
}
# цель-сборки цель-папки имя-файла-запуска имя-в-zip .exe папка-в-релизах
for w in $WANT; do
  case $w in
    linux-x64)   build x86_64-unknown-linux-gnu.2.31  x86_64-unknown-linux-gnu  cynix Linux-x64   ""   Linux/x64 ;;
    linux-arm64) build aarch64-unknown-linux-gnu.2.31 aarch64-unknown-linux-gnu cynix Linux-ARM64 ""   Linux/ARM64 ;;
    windows)     build x86_64-pc-windows-gnu          x86_64-pc-windows-gnu     Cynix Windows     .exe Windows ;;
    *) echo "неизвестная сборка: $w (windows, linux-x64, linux-arm64)"; exit 1 ;;
  esac
done
(cd "$OUT" && find . -name '*.zip' | sort | xargs sha256sum > SHA256SUMS.txt)
rm -rf "$TMP"; echo "готово: $OUT"
./scripts/clean_target.sh
