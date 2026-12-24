// Весь путь моста на этом компьютере: узел Cynix (regtest), локальная цепь Ethereum, два хранителя.
// Сначала: cargo build -p nxc-node -p nxc-wallet -p nxc-bridge. Запуск: npm run e2e. Кошельки одноразовые.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { ethers } from "ethers";
import { deploy, localChain } from "./chain.mjs";

const bin = (n) => fileURLToPath(new URL(`../target/debug/${n}`, import.meta.url));
const dir = mkdtempSync(join(tmpdir(), "cynix-bridge-e2e-"));
const env = { ...process.env, NXC_WALLET_PASSWORD: "test-password", NXC_BRIDGE_PASSWORD: "test-password" };
const NODE = "127.0.0.1:19433", NXC = 100_000_000n, at = (f) => join(dir, f);
const run = (n, ...a) => execFileSync(bin(n), a, { env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
const wallet = (cmd, name, ...a) => run("nxc-wallet", cmd, "--file", at(name + ".wallet"), "--net", "regtest", ...a);
const balance = (name) => { const m = /Баланс:\s+([\d.]+)/.exec(wallet("balance", name, "--node", NODE)); const [i, f = ""] = m[1].split("."); return BigInt(i) * NXC + BigInt(f.padEnd(8, "0")); };
const kids = [], sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let ok = 0;
const check = (c, what) => { if (!c) throw new Error("НЕ ТАК: " + what); ok++; console.log("  +", what); };
const until = async (what, f, secs = 40) => { for (const end = Date.now() + secs * 1000; Date.now() < end; await sleep(300)) { try { const v = await f(); if (v) return v; } catch (e) { if (e.message.startsWith("НЕ ТАК")) throw e; } } throw new Error("не дождались: " + what); };
const start = (n, ...a) => { const p = spawn(bin(n), a, { env, stdio: ["ignore", "pipe", "pipe"] }); p.text = ""; for (const s of [p.stdout, p.stderr]) s.on("data", (d) => (p.text += d)); kids.push(p); return p; };
const kill = (p) => new Promise((r) => { if (p.exitCode !== null || p.signalCode) return r(); p.on("exit", r); p.kill("SIGKILL"); });

const chain = await localChain(18546);
try {
  for (const w of ["user", "bridge", "back"]) wallet("new", w);
  const addr = Object.fromEntries(["user", "bridge", "back"].map((w) => [w, wallet("address", w).trim()]));
  start("nxc-node", "--net", "regtest", "--listen", NODE, "--data", at("node"), "--no-seeds", "--dev-clock", "--mine", "--mine-every-ms", "50", "--miner", addr.user);
  const guards = ["g1", "g2", "g3"].map((g) => /0x\w{40}/.exec(run("nxc-bridge", "keygen", "--key", at(g)))[0]);
  const me = await chain.provider.getSigner(0);
  const c = await deploy(me, guards, 2, 1_000_000n * NXC, 100_000n * NXC, NXC);
  const contract = await c.getAddress();
  const send = (who, to, amount, memo) => wallet("send", who, "--node", NODE, "--to", to, "--amount", String(amount), ...(memo ? ["--memo", memo] : []));
  const bridge = (name, ...a) => start("nxc-bridge", "run", "--net", "regtest", "--node", NODE, "--eth", chain.url, "--eth-chain", "31337", "--eth-depth", "2",
    "--contract", contract, "--bridge", addr.bridge, "--start-height", "0", "--eth-start", "0", "--dir", at(name), ...a);
  const blocks = (n) => chain.provider.send("hardhat_mine", ["0x" + n.toString(16)]);

  await until("награды майнера созреют", () => balance("user") > 200n * NXC, 60);
  let main = bridge("b1", "--key", at("g1"), "--wallet", at("bridge.wallet"));
  const second = bridge("b2", "--key", at("g2"));

  console.log("Cynix → Ethereum");
  send("user", addr.bridge, 50, "eth:" + me.address);
  const files = await until("подписи двух хранителей", () => { const l = ["b1", "b2"].flatMap((b) => readdirSync(at(b + "/mint")).filter((f) => f.endsWith(".json")).map((f) => at(`${b}/mint/${f}`))); return l.length === 2 && l; });
  const one = JSON.parse(run("nxc-bridge", "combine", files[0])), both = JSON.parse(run("nxc-bridge", "combine", ...files));
  const refused = async (data) => { try { await (await me.sendTransaction({ to: contract, data })).wait(); return false; } catch { return true; } };
  check(await refused(one.data), "одной подписи мало");
  await (await me.sendTransaction({ to: contract, data: both.data })).wait();
  check(await c.balanceOf(me.address) === 50n * NXC, "50 NXC заморожены — 50 wNXC выпущены");
  check(await refused(both.data), "второй раз по тем же подписям — нельзя");

  console.log("Ошибка в записке");
  send("user", addr.bridge, 5, "eth:0x123");
  await until("возврат", () => main.text.includes("выплата refund:"));
  await until("баланс моста снова 50", () => balance("bridge") === 50n * NXC);
  check(true, "перевод с негодной запиской вернулся");

  console.log("Ethereum → Cynix");
  const key = ethers.hexlify(bech32(addr.back));
  await (await c.burn(20n * NXC, key)).wait();
  await sleep(4000);
  check(balance("back") === 0n, "пока блок Ethereum не надёжен — не платим");
  await blocks(3);
  const paid = await until("возврат 20 NXC", () => balance("back"));
  check(paid > 19n * NXC && paid < 20n * NXC, `сожжено 20 wNXC — пришло ${ethers.formatUnits(paid, 8)} NXC (минус комиссия)`);
  check(balance("bridge") === 30n * NXC && await c.totalSupply() === 30n * NXC, "заморожено 30 = копий 30");

  console.log("Сбои");
  await kill(main); main = bridge("b1", "--key", at("g1"), "--wallet", at("bridge.wallet"));
  await until("мост поднялся", () => main.text.includes("подписей нужно"));
  const twin = bridge("b1", "--wallet", at("bridge.wallet"));
  await until("второй мост на той же папке отказался", () => twin.exitCode === 1);
  // Сжигание, пока мост падает; потом книга потеряна совсем.
  await (await c.burn(10n * NXC, key)).wait(); await blocks(3);
  await until("выплата подписана", () => main.text.includes(":1: "));
  await kill(main); rmSync(at("b1/book.json"));
  main = bridge("b1", "--key", at("g1"), "--wallet", at("bridge.wallet"));
  await until("баланс моста 20", () => balance("bridge") === 20n * NXC);
  await sleep(7000);
  check(balance("bridge") === 20n * NXC, "после сбоя и потери книги мост цел: 20 NXC");
  check(balance("back") < 30n * NXC && balance("back") > 29n * NXC, "дважды не заплачено");
  await kill(main); main = bridge("b1", "--key", at("g1"), "--wallet", at("bridge.wallet"));

  console.log("Кража: монеты моста ушли мимо него");
  send("bridge", addr.user, 15); await until("ушли", () => balance("bridge") < 6n * NXC);
  await (await c.burn(4n * NXC, key)).wait(); await blocks(3);
  await until("тревога", () => main.text.includes("ТРЕВОГА"));
  check(!main.text.includes("выплата burn:" + contract.slice(2).toLowerCase() + ":2"), "тревога поднята, выплаты остановлены");
  second.kill();
  console.log(`весь путь: ${ok} проверок прошли`);
} catch (e) {
  for (const k of kids.filter((k) => k.spawnfile.endsWith("nxc-bridge"))) console.error("--- мост\n" + k.text);
  console.error(e.stderr?.toString() || e); process.exitCode = 1;
} finally { for (const k of kids) await kill(k); chain.stop(); if (existsSync(dir)) rmSync(dir, { recursive: true }); }

// Ключ из адреса Cynix (bech32m, приставка m): контрольную сумму уже проверил кошелёк.
export function bech32(a) {
  const abc = "qpzry9x8gf2tvdw0s3jn54khce6mua7l", s = a.toLowerCase(), d = [...s.slice(s.lastIndexOf("1") + 1, -6)].map((x) => abc.indexOf(x));
  const out = []; let acc = 0, bits = 0;
  for (const v of d) { acc = (acc << 5) | v; bits += 5; if (bits >= 8) { bits -= 8; out.push((acc >> bits) & 255); acc &= (1 << bits) - 1; } }
  return Uint8Array.from(out);
}
