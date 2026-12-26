// Страница майнинга (J-142, docs/WEB.md). Начинает только по кнопке; знает адрес награды, ключей не знает.
(async () => {
  if (top !== self) { document.documentElement.remove(); return; } // чужой сайт не должен майнить чужими руками
  const { net, blocks, wallet } = window.CYNIX_MINE, V = new URL(document.currentScript.src).search, $ = id => document.getElementById(id);
  const [a0, l0] = location.hash.slice(1).split('/');
  const I = await window.CYNIX_LANG('mine', l0, () => texts());
  let workers = [], timer = 0, key = '', height = 0, hashes = [], found = 0, lock = null, state = () => I.t.idle, diff = 0, mat = 100, run = 0;
  const max = navigator.hardwareConcurrency || 2, api = p => fetch('../api/' + p).then(r => r.json());
  const span = s => s < 90 ? I.f(I.t.u[0], Math.max(1, Math.round(s))) : s < 5400 ? I.f(I.t.u[1], Math.round(s / 60)) : I.f(I.t.u[2], Math.round(s / 3600));
  const say = f => { state = f; $('state').textContent = f(); };
  function log(h, f) { let el = document.getElementById('b' + h); if (!el) { el = document.createElement('div'); el.id = 'b' + h; if (!$('log').firstElementChild) $('log').textContent = ''; $('log').prepend(el); } el.textContent = f(); }

  async function rpc(body) {
    const r = await fetch('../rpc', { method: 'POST', body }); if (!r.ok) throw 0;
    return new Uint8Array(await r.arrayBuffer());
  }
  async function poll(my) {
    try {
      const s = await api('status'); if (my !== run) return;
      if (s.ok && s.launch_time * 1000 > Date.now()) { say(() => I.f(I.t.early, new Date(s.launch_time * 1000).toLocaleString(I.code))); timer = setTimeout(poll, 5000, my); return; }
      const r = await rpc(wasm_bindgen.request($('addr').value.trim())), d = JSON.parse(wasm_bindgen.describe(net, r)); if (my !== run) return;
      if (!d.ok) throw 0;
      if (d.prev + d.open !== key) { key = d.prev + d.open; height = d.height; for (const w of workers) w.postMessage({ job: r }); }
      if (s.ok) { mat = s.maturity; diff = s.kawpow_difficulty; if (!s.phone_mining) { stop(); say(() => I.t.hard); return; } }
      // Сразу после блока сведения о сети ещё старые: срок неизвестен, берём полный.
      const left = s.height === d.height - 1 ? s.any_algo_at - Date.now() / 1000 : s.any_algo_at - s.time, h = height;
      say(d.open ? () => I.f(I.t.work, h) : () => I.f(I.t.wait, h, span(Math.max(5, left))));
    } catch { if (my !== run) return; key = ''; say(() => I.t.off); }
    timer = setTimeout(poll, 3000, my);
  }
  async function win(block) {
    const h = height, me = $('addr').value.trim().toUpperCase();
    log(h, () => I.f(I.t.sent, h));
    try { await rpc(block); } catch { /* судьбу блока покажет проверка ниже */ }
    for (let i = 0; i < 8; i++) {
      await new Promise(r => setTimeout(r, 2000));
      const b = await api('block/' + h).catch(() => ({}));
      if (b.ok) { const mine = b.miner === me; if (mine) $('found').textContent = ++found; const sum = String(b.reward).replace(/\.?0+$/, ''); log(h, () => mine ? I.f(I.t.won, h, sum, mat) : I.f(I.t.lost, h)); return; }
    }
    log(h, () => I.f(I.t.lost, h));
  }
  function draw() {
    const now = Date.now(); hashes = hashes.filter(x => now - x[0] < 10000);
    const secs = Math.max(1, Math.min(10, (now - (hashes[0]?.[0] || now)) / 1000)), rate = Math.round(hashes.reduce((s, x) => s + x[1], 0) / secs);
    $('rate').textContent = rate; $('eta').textContent = rate && diff ? '≈ ' + span(diff / rate) : '—';
  }
  const awake = async () => { try { lock = await navigator.wakeLock?.request('screen'); } catch { lock = null; } };
  async function start() {
    if (!wasm_bindgen.request($('addr').value.trim()).length) return say(() => I.t.bad);
    const my = ++run; key = ''; document.body.classList.add('on'); $('title').textContent = I.t.on; say(() => I.t.prep); awake();
    for (let part = 0; part < Number($('power').value); part++) {
      const w = new Worker('worker.js' + V);
      w.onmessage = ({ data: d }) => { if (d.block) win(d.block); else hashes.push([Date.now(), d.n]); };
      // Начало номеров случайное: два телефона с одним адресом не должны считать одно и то же.
      w.postMessage({ net, part: (crypto.getRandomValues(new Uint16Array(1))[0] & 0xffc0) | part & 0x3f }); workers.push(w);
    }
    poll(my);
  }
  function stop() { run++; clearTimeout(timer); workers.forEach(w => w.terminate()); workers = []; hashes = []; lock?.release(); lock = null; document.body.classList.remove('on'); $('title').textContent = I.t.start; say(() => I.t.idle); }
  const on = () => workers.length > 0;
  function texts() {
    $('net').textContent = net === 'mainnet' ? I.t.main : I.t.test; $('title').textContent = on() ? I.t.on : I.t.start; $('go').setAttribute('aria-label', I.t.start);
    $('l1').textContent = I.t.rate; $('l2').textContent = I.t.eta; $('l3').textContent = I.t.found; $('la').textContent = I.t.addr; $('lp').textContent = I.f(I.t.power, $('power').value, max); $('lj').textContent = I.t.log; if (!$('log').firstElementChild) $('log').textContent = I.t.empty; $('note').textContent = I.t.note + (net === 'mainnet' ? '' : ' ' + I.t.notetest);
    if (blocks) { $('blocks').hidden = false; $('blocks').href = blocks; $('blocks').textContent = I.t.blocks; } $('state').textContent = state();
  }
  $('power').max = max; $('power').value = Math.max(1, Math.floor(max / 2));
  $('power').oninput = () => { $('lp').textContent = I.f(I.t.power, $('power').value, max); };
  $('power').onchange = $('addr').onchange = () => { if (on()) { stop(); start(); } };
  $('addr').value = decodeURIComponent(a0 || '');
  document.addEventListener('visibilitychange', () => { if (!document.hidden && on()) awake(); });
  setInterval(draw, 1000); texts();
  $('go').disabled = true;
  wasm_bindgen({ module_or_path: 'miner_bg.wasm' + V }).then(() => { $('go').disabled = false; $('go').onclick = () => on() ? stop() : start(); });
})();
