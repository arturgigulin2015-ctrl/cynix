# Cynix (NXC) — ready-made programs

Download the zip for your system, unpack, run `cynix` (`cynix.exe` on Windows). Nothing to compile.

**Source code:** https://github.com/arturgigulin2015-ctrl/cynix — every build here is made from that code
(`scripts/release.sh`).

| Folder | System |
|---|---|
| [`windows/`](windows) | Windows 10 / 11, 64-bit |
| [`linux/x86_64/`](linux/x86_64) | Linux, ordinary PC (glibc 2.31+: Ubuntu 20.04+, Debian 11+) |
| [`linux/aarch64/`](linux/aarch64) | Linux ARM 64-bit (servers, Raspberry Pi 4/5) |

Inside the zip:
```
cynix-<version>/
  cynix(.exe)     ← start this
  bin/            ← launcher, node, wallet, miner, GPU bridge — separate files
  README.txt  LICENSE.txt
```
Check files against `SHA256SUMS.txt`.

**Status:** testnet. Coins have no value yet.

License: GPL-3.0-or-later; authors and notice — in the source repository.
