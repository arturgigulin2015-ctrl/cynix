// Кошелёк (WebAssembly) в отдельном потоке: он ждёт ответов сети, а экран при этом не замирает.
// Здесь только средства браузера: часы, пауза, файлы, запрос к шлюзу.
importScripts('wallet.js' + location.search); // ?v=… — номер сборки: иначе браузер смешает старые и новые файлы
let files = {}, url = '', ready;
let cell = null;
try { cell = new Int32Array(new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }).buffer); } catch { /* пауза ниже — без него */ }

self.host = {
  now: () => BigInt(Date.now()),
  sleep: ms => {
    try { if (cell) { Atomics.wait(cell, 0, 0, ms); return; } } catch { cell = null; }
    for (const end = Date.now() + ms; Date.now() < end;);
  },
  read: path => files[path],
  write: (path, data) => { files[path] = data.slice(); postMessage({ write: path, data: files[path] }); },
  remove: path => { delete files[path]; postMessage({ write: path, data: null }); },
  rpc: frames => {
    const x = new XMLHttpRequest();
    x.open('POST', url, false); x.responseType = 'arraybuffer';
    try { x.send(frames.slice()); } catch { throw 'нет связи с сетью'; }
    if (x.status !== 200) throw x.status === 429 ? 'слишком много запросов, подождите' : 'сеть не ответила';
    return new Uint8Array(x.response);
  },
};

onmessage = async ({ data: m }) => {
  if (m.start) { files = m.files; url = new URL('rpc', m.gateway).href; ready = wasm_bindgen({ module_or_path: 'wallet_bg.wasm' + location.search }); return; }
  if (m.file) { if (m.data) files[m.file] = m.data; else delete files[m.file]; return; }
  let out;
  try { await ready; out = wasm_bindgen[m.fn](...m.args); }
  catch (e) { out = JSON.stringify({ ok: false, error: 'io', text: 'Кошелёк остановился, обновите страницу. ' + e }); }
  postMessage({ id: m.id, out });
};
