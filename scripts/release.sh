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
build() { # цель-сборки цель-папки os arch .exe папка-в-релизах
  cargo zigbuild --release -p nxc-node -p nxc-wallet -p nxc-miner -p nxc-launcher --target "$1"
  local d="$TMP/$3-$4/cynix-$V"; mkdir -p "$d/bin"
  for b in $BINS; do cp "target/$2/release/$b$5" "$d/bin/"; done
  cp "target/$2/release/cynix$5" "$d/"; cp LICENSE "$d/LICENSE.txt"; echo "$V" > "$d/bin/version.txt"
  printf 'Cynix (NXC) %s — testnet\n\nRun "cynix%s". It starts the launcher (bin/nxc-launcher), which starts node, wallet and miner.\nPrograms in bin/ are separate files: an update replaces only the changed ones.\n\nSource code: https://github.com/arturgigulin2015-ctrl/cynix\nLicense: GPL-3.0-or-later (LICENSE.txt)\n' "$V" "$5" > "$d/README.txt"
  mkdir -p "$OUT/$6"; rm -f "$OUT/$6/cynix-$V-$3-$4.zip"
  (cd "$TMP/$3-$4" && zip -qr "$OUT/$6/cynix-$V-$3-$4.zip" "cynix-$V")
}
build x86_64-unknown-linux-gnu.2.31  x86_64-unknown-linux-gnu  linux   x86_64  ""   linux/x86_64
build aarch64-unknown-linux-gnu.2.31 aarch64-unknown-linux-gnu linux   aarch64 ""   linux/aarch64
build x86_64-pc-windows-gnu          x86_64-pc-windows-gnu     windows x86_64  .exe windows
(cd "$OUT" && find . -name '*.zip' | sort | xargs sha256sum > SHA256SUMS.txt)
rm -rf "$TMP"; echo "готово: $OUT"
