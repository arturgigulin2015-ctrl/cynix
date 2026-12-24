// Проверки контракта на локальной цепи. Запуск: npm test
import { ethers } from "ethers";
import { deploy, localChain } from "./chain.mjs";
const chain = await localChain(18545);
let n = 0;
const ok = (c, what) => { if (!c) throw new Error("НЕ ТАК: " + what); n++; };
const NXC = 100_000_000n;
try {
  const [user, other] = [await chain.provider.getSigner(0), await chain.provider.getSigner(1)];
  const keys = [11, 12, 13].map((i) => new ethers.Wallet(ethers.zeroPadValue(ethers.toBeHex(i), 32))).sort((a, b) => (a.address.toLowerCase() < b.address.toLowerCase() ? -1 : 1));
  const thief = new ethers.Wallet(ethers.zeroPadValue("0x63", 32));
  const c = await deploy(user, keys.map((k) => k.address), 2, 1000n * NXC, 500n * NXC, NXC);
  const domain = { name: "Wrapped NXC", version: "1", chainId: (await chain.provider.getNetwork()).chainId, verifyingContract: await c.getAddress() };
  const types = { Mint: [{ name: "depositId", type: "bytes32" }, { name: "to", type: "address" }, { name: "amount", type: "uint64" }] };
  const sign = (who, id, to, amount, d = domain) => Promise.all(who.map((k) => k.signTypedData(d, types, { depositId: ethers.id(id), to, amount })));
  const fails = async (name, tx) => { try { await (await tx()).wait(); } catch (e) { const got = e.revert?.name ?? c.interface.parseError(e.data ?? e.info?.error?.data?.data ?? e.info?.error?.data ?? "0x")?.name; ok(got === name, `${name}, а вышло ${got ?? e.message}`); return; } ok(false, "должно отклонить: " + name); };
  const U = user.address, mint = (id, to, a, s) => c.mint(ethers.id(id), to, a, s);
  const good = await sign(keys.slice(0, 2), "d1", U, 100n * NXC);

  await fails("BadSignatures", () => mint("d1", U, 100n * NXC, good.slice(0, 1)));            // одной мало
  await fails("BadSignatures", () => mint("d1", U, 100n * NXC, [good[0], good[0]]));          // одна дважды
  await fails("BadSignatures", () => mint("d1", U, 100n * NXC, [good[1], good[0]]));          // не по порядку
  await fails("BadSignatures", () => mint("d1", U, 101n * NXC, good));                        // чужая сумма
  await fails("BadSignatures", () => mint("d1", other.address, 100n * NXC, good));            // чужой получатель
  await fails("BadSignatures", () => mint("d2", U, 100n * NXC, good));                        // чужой номер
  const bad = [...await sign([keys[0]], "d1", U, 100n * NXC), ...await sign([thief], "d1", U, 100n * NXC)];
  await fails("BadSignatures", () => mint("d1", U, 100n * NXC, bad));
  await fails("BadSignatures", () => mint("d1", U, 100n * NXC, bad.slice().reverse()));       // вор среди подписей
  for (const d of [{ ...domain, chainId: 1n }, { ...domain, verifyingContract: other.address }])
    { const s = await sign(keys.slice(0, 2), "d1", U, 100n * NXC, d); await fails("BadSignatures", () => mint("d1", U, 100n * NXC, s)); } // другая сеть, другой контракт
  await (await c.connect(other).mint(ethers.id("d1"), U, 100n * NXC, good)).wait();           // предъявить может любой
  ok(await c.balanceOf(U) === 100n * NXC && await c.decimals() === 8n, "выпуск");
  await fails("AlreadyMinted", () => mint("d1", U, 100n * NXC, good));

  // Дневной лимит 500 и общий предел 1000.
  const m = async (id, a, who = keys.slice(1)) => mint(id, U, a * NXC, await sign(who, id, U, a * NXC));
  await (await m("d3", 400n)).wait();
  await fails("OverDailyLimit", () => m("d4", 1n));
  await chain.provider.send("evm_increaseTime", [86400]); await (await m("d5", 500n)).wait();
  await chain.provider.send("evm_increaseTime", [86400]);
  await fails("OverCap", () => m("d6", 1n));

  // Пауза: ставит один, снимают двое; сжигать можно всегда.
  await fails("NotSigner", () => c.pause());
  const [k0] = keys.map((k) => k.connect(chain.provider));
  await (await user.sendTransaction({ to: k0.address, value: ethers.parseEther("1") })).wait();
  await (await c.connect(k0).pause()).wait();
  const key = ethers.id("адрес Cynix");
  await fails("BadBurn", () => c.burn(NXC - 1n, key)); await fails("BadBurn", () => c.burn(NXC, ethers.ZeroHash));
  const r = await (await c.burn(300n * NXC, key)).wait();
  const e = c.interface.parseLog(r.logs.find((l) => c.interface.parseLog(l)?.name === "Burned")).args;
  ok(e.id === 0n && e.nxcKey === key && e.amount === 300n * NXC && await c.totalSupply() === 700n * NXC, "сжигание");
  await fails("ERC20InsufficientBalance", () => c.burn(701n * NXC, key));
  await fails("MintingPaused", () => m("d7", 1n));
  const un = (who, round) => Promise.all(who.map((k) => k.signTypedData(domain, { Unpause: [{ name: "round", type: "uint256" }] }, { round })));
  const s1 = await un([keys[0]], 0); await fails("BadSignatures", () => c.unpause(s1));
  const s2 = await un(keys.slice(0, 2), 0); await (await c.unpause(s2)).wait(); await (await m("d7", 1n)).wait();
  await (await c.connect(k0).pause()).wait(); await fails("BadSignatures", () => c.unpause(s2));  // старые подписи не годятся

  const arr = keys.map((k) => k.address);
  for (const a of [[arr, 0], [arr, 4], [[arr[0], arr[0]], 1], [[ethers.ZeroAddress], 1]]) { let bad = false; try { await deploy(user, ...a, 1, 1, 1); } catch { bad = true; } ok(bad, "плохие настройки"); }
  console.log(`контракт: ${n} проверок прошли`);
} finally { chain.stop(); }
