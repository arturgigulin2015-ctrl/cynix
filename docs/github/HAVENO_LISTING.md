<!-- Черновик заявки в github.com/haveno-dex/listing. НЕ отправлена. Отправлять после запуска основной сети и сайта-обозревателя; отправляет или разрешает отправить пользователь. -->
# [Crypto] Add Cynix (NXC)

- [x] I confirm there are no other open issues about this asset
- [x] I understand that to actually add the asset to Haveno, a PR from the developers/community of the proposed asset might be necessary
- [x] I understand that adding the asset is at discretion of the Haveno Core Team and applying doesn't necessarily imply acceptance

### What's the ticker symbol of the project?
NXC

### Why should it be added to Haveno? How would it benefit the project and the community?
Cynix is a small proof-of-work coin with its own chain, written in Rust. Half of the blocks are mined on CPUs (RandomX, the same algorithm as Monero), half on GPUs (KawPoW). There is no bridge or token, so a direct XMR/NXC trade is the natural way for miners to exchange it.

### Is it an Ethereum token (ERC-20)?
- [ ] Yes
- [x] No

### Was the coin pre-mined before public launch?
- [ ] Yes
- [x] No

### Is there a dev fee for the project maintainers?
- [x] Yes: 5% of the block reward and a share of transaction fees go to a public project fund.
- [ ] No

### Please provide resources about the project (Website, Twitter, etc)
- Source code: https://github.com/arturgigulin2015-ctrl/cynix
- Block explorer: https://cynix-block.github.io (test network for now), public API: https://cynix-block.github.io/#/api
- Main network launch date: TODO

### Additional notes
We will write the implementation PR (address validation and payment proof) ourselves.
