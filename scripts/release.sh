#!/usr/bin/env bash
# Готовые сборки: Linux x86_64, Linux ARM (aarch64), Windows x86_64 — J-078.
# Нужны: cargo-zigbuild и zig (pip install ziglang), цели rustup из списка ниже.
# ./scripts/release.sh <папка-клона-cynix-releases>
set -euo pipefail
OUT=${1:?папка клона cynix-releases}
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
  mkdir -p "$OUT/$6"; rm -f "$OUT/$6/"*.zip
  (cd "$TMP/$4" && zip -qr "$OUT/$6/Cynix-$V-$4.zip" Cynix)
}
# цель-сборки цель-папки имя-файла-запуска имя-в-zip .exe папка-в-релизах
build x86_64-unknown-linux-gnu.2.31  x86_64-unknown-linux-gnu  cynix Linux-x64   ""   Linux/x64
build aarch64-unknown-linux-gnu.2.31 aarch64-unknown-linux-gnu cynix Linux-ARM64 ""   Linux/ARM64
build x86_64-pc-windows-gnu          x86_64-pc-windows-gnu     Cynix Windows     .exe Windows
(cd "$OUT" && find . -name '*.zip' | sort | xargs sha256sum > SHA256SUMS.txt)
rm -rf "$TMP"; echo "готово: $OUT"
