// Собрать контракт: WrappedNXC.sol → WrappedNXC.json (описание и байты). Запуск: npm run build
import { readFileSync, writeFileSync } from "node:fs";
import solc from "solc";
const src = (f) => readFileSync(new URL(f, import.meta.url), "utf8");
const input = {
  language: "Solidity",
  sources: { "WrappedNXC.sol": { content: src("WrappedNXC.sol") } },
  settings: { optimizer: { enabled: true, runs: 200 }, evmVersion: "cancun", outputSelection: { "*": { "*": ["abi", "evm.bytecode.object"] } } },
};
const out = JSON.parse(solc.compile(JSON.stringify(input), { import: (p) => ({ contents: src("node_modules/" + p) }) }));
// Предупреждения чужой библиотеки не показываем, свои — да.
for (const e of (out.errors ?? []).filter((e) => e.severity === "error" || e.sourceLocation?.file === "WrappedNXC.sol")) console.error(e.formattedMessage);
if ((out.errors ?? []).some((e) => e.severity === "error")) process.exit(1);
const c = out.contracts["WrappedNXC.sol"].WrappedNXC;
writeFileSync(new URL("WrappedNXC.json", import.meta.url), JSON.stringify({ compiler: solc.version(), abi: c.abi, bytecode: "0x" + c.evm.bytecode.object }, null, 1) + "\n");
console.log("собрано:", c.evm.bytecode.object.length / 2, "байт");
