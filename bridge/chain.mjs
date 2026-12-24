// Локальная цепь Ethereum на этом компьютере — для проверок. Ключи тестовые и всем известные.
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { ethers } from "ethers";
export const artifact = JSON.parse(readFileSync(new URL("WrappedNXC.json", import.meta.url), "utf8"));
export async function localChain(port) {
  const p = spawn(process.execPath, ["node_modules/hardhat/dist/src/cli.js", "node", "--port", String(port)], { cwd: new URL(".", import.meta.url), stdio: "ignore", env: { ...process.env, HARDHAT_DISABLE_TELEMETRY_PROMPT: "true", DO_NOT_TRACK: "1" } });
  // Сначала дождаться порта: ethers сам по себе шумно повторяет попытки.
  const url = `http://127.0.0.1:${port}`;
  for (let i = 0; ; i++) {
    try { await fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: '{"jsonrpc":"2.0","id":1,"method":"eth_chainId","params":[]}' }); break; }
    catch (e) { if (i > 75 || p.exitCode !== null) { p.kill(); throw new Error("локальная цепь не запустилась"); } await new Promise((r) => setTimeout(r, 200)); }
  }
  const provider = new ethers.JsonRpcProvider(url, undefined, { cacheTimeout: -1, pollingInterval: 50 });
  return { provider, url, stop: () => { provider.destroy(); p.kill(); } };
}
export async function deploy(signer, ...args) {
  const c = await new ethers.ContractFactory(artifact.abi, artifact.bytecode, signer).deploy(...args);
  return c.waitForDeployment();
}
