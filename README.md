# Cynix (NXC)

A cryptocurrency written in Rust: hybrid proof-of-work (RandomX for CPU, KawPoW for GPU), service nodes, a
hard supply limit of 50M NXC with self-regulating fees.

**Status:** the main network opened on January 1, 2027, 12:00 UTC. New and experimental software: use it at your own risk.

## Download ready-made programs
Compiled builds are in the releases repository: **https://github.com/arturgigulin2015-ctrl/cynix-releases**
(node, wallet, CPU miner, GPU bridge, launcher).

## Build from source
```bash
cargo build --release
```
Programs appear in `target/release/`: `nxc-launcher` (start here), `nxc-node`, `nxc-wallet`, `nxc-miner`, `nxc-stratum`.

## Documentation
- Specification (Russian): [docs/spec/SPEC.md](docs/spec/SPEC.md)
- Project docs (Russian): [docs/README.md](docs/README.md)

## License
GPL-3.0-or-later — see [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md). Forks must credit the original
project and author and stay open source. Authors: [AUTHORS.md](AUTHORS.md).
