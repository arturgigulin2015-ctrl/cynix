# Cynix (NXC) — ready-made programs

Download the zip for your system, unpack, run `Cynix.exe` (Windows) or `cynix` (Linux). Nothing to compile.

**Source code:** https://github.com/arturgigulin2015-ctrl/cynix — every build here is made from that code
(`scripts/release.sh`).

| Folder | System |
|---|---|
| [`Windows/`](Windows) | Windows 10 / 11, 64-bit |
| [`Linux/x64/`](Linux/x64) | Linux, ordinary PC (glibc 2.31+: Ubuntu 20.04+, Debian 11+) |
| [`Linux/ARM64/`](Linux/ARM64) | Linux ARM 64-bit (servers, Raspberry Pi 4/5) |

Inside the zip:
```
Cynix/
  Cynix.exe / cynix   ← start this
  programs/           ← launcher, node, wallet, miner, GPU bridge — separate files
  LICENSE.txt
```
**Window (graphical app):** included in the Linux x64 build (`programs/cynix-app`, needs WebKitGTK 4.1 — present on Ubuntu 22.04+ desktop). Windows and Linux ARM builds are terminal-only for now.

Check files against `SHA256SUMS.txt`.

**Status:** testnet. Coins have no value yet.

License: GPL-3.0-or-later; authors and notice — in the source repository.
