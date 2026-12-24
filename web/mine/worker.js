// Один поток перебора. Кусками, чтобы между ними принимать новую заготовку и «стоп».
importScripts('miner.js' + location.search);
let m, part, ready, busy = false;
const BATCH = 8;
function step() {
  const t = performance.now(), block = m.run(BATCH);
  postMessage({ n: BATCH, ms: performance.now() - t });
  if (block.length) { busy = false; postMessage({ block }, [block.buffer]); return; }
  if (busy) setTimeout(step);
}
onmessage = async ({ data: d }) => {
  if (d.net) { part = d.part; ready = wasm_bindgen({ module_or_path: 'miner_bg.wasm' + location.search }).then(() => { m = new wasm_bindgen.Miner(d.net); }); return; }
  await ready;
  const was = busy; busy = m.set(d.job, part);
  if (busy && !was) setTimeout(step);
};
