// Страница майнинга (J-142, docs/WEB.md). Начинает только по кнопке; знает адрес награды, ключей не знает.
(() => {
  if (top !== self) { document.documentElement.remove(); return; } // чужой сайт не должен майнить чужими руками
  const { net, blocks, wallet } = window.CYNIX_MINE, V = new URL(document.currentScript.src).search, $ = id => document.getElementById(id);
  const T = {
    ru: { test: 'Тестовая сеть', blocks: 'Блоки', start: 'Начать майнинг', on: 'Майнинг идёт', idle: 'Нажмите на кирку', rate: 'Попыток в секунду', eta: 'Блок в среднем за', found: 'Найдено блоков', addr: 'Адрес, куда придёт награда', power: (n, m) => `Мощность: ${n} из ${m} потоков`, log: 'Журнал', empty: 'Пока пусто', prep: 'Готовимся, несколько секунд…', work: h => `Ищем блок ${h}`, wait: (h, s) => `Блок ${h} сейчас ищут процессоры. Наша очередь через ${s} или раньше, как только его найдут`, off: 'Нет связи с сетью, пробуем снова', bad: 'В адресе ошибка. Скопируйте его из кошелька целиком', sent: h => `Блок ${h} найден, проверяем…`, won: (h, r, mat) => `Блок ${h} ваш: +${r} NXC. Награда созреет через ${mat} блоков`, early: d => `Сеть стартует ${d}, раньше блок не примут. Начнём сами, оставьте страницу открытой`, lost: h => `Блок ${h}: кто-то успел раньше`, hard: 'Сеть выросла: телефону или браузеру блок уже не найти. Майнить можно программой на компьютере.', note: 'Держите страницу открытой, а экран включённым: в фоне телефон останавливает работу. Телефон греется и тратит батарею, лучше на зарядке. Монеты тестовой сети ничего не стоят.', u: ['с', 'мин', 'ч'] },
    en: { test: 'Test network', blocks: 'Blocks', start: 'Start mining', on: 'Mining', idle: 'Tap the pickaxe', rate: 'Tries per second', eta: 'Average time per block', found: 'Blocks found', addr: 'Address that receives the reward', power: (n, m) => `Power: ${n} of ${m} threads`, log: 'Log', empty: 'Nothing yet', prep: 'Getting ready, a few seconds…', work: h => `Searching for block ${h}`, wait: (h, s) => `Block ${h} is for computer processors now. Our turn is in ${s}, or sooner once it is found`, off: 'No connection to the network, retrying', bad: 'This address has a mistake. Copy all of it from the wallet', sent: h => `Block ${h} found, checking…`, won: (h, r, mat) => `Block ${h} is yours: +${r} NXC. The reward matures in ${mat} blocks`, early: d => `The network starts at ${d}. Keep the page open and it will begin by itself`, lost: h => `Block ${h}: someone was faster`, hard: 'The network has grown: a phone or browser can no longer find a block. Use the program on a computer to mine.', note: 'Keep this page open and the screen on: phones pause work in the background. The phone gets warm and uses battery, so plug it in. Test network coins have no value.', u: ['s', 'min', 'h'] },
  };
  const [a0, l0] = location.hash.slice(1).split('/');
  let lang = T[l0] ? l0 : localStorage.getItem('lang') || (navigator.language.startsWith('ru') ? 'ru' : 'en'); if (!T[lang]) lang = 'en';
  let L = T[lang], workers = [], timer = 0, key = '', height = 0, hashes = [], found = 0, lock = null, state = () => L.idle, diff = 0, mat = 100, run = 0;
  const max = navigator.hardwareConcurrency || 2, api = p => fetch('../api/' + p).then(r => r.json());
  const span = s => s < 90 ? `${Math.max(1, Math.round(s))} ${L.u[0]}` : s < 5400 ? `${Math.round(s / 60)} ${L.u[1]}` : `${Math.round(s / 3600)} ${L.u[2]}`;
  const say = f => { state = f; $('state').textContent = f(); };
  function log(h, f) { let el = document.getElementById('b' + h); if (!el) { el = document.createElement('div'); el.id = 'b' + h; if (!$('log').firstElementChild) $('log').textContent = ''; $('log').prepend(el); } el.textContent = f(); }

  async function rpc(body) {
    const r = await fetch('../rpc', { method: 'POST', body }); if (!r.ok) throw 0;
    return new Uint8Array(await r.arrayBuffer());
  }
  async function poll(my) {
    try {
      const s = await api('status'); if (my !== run) return;
      if (s.ok && s.launch_time * 1000 > Date.now()) { say(() => L.early(new Date(s.launch_time * 1000).toLocaleString(lang))); timer = setTimeout(poll, 5000, my); return; }
      const r = await rpc(wasm_bindgen.request($('addr').value.trim())), d = JSON.parse(wasm_bindgen.describe(net, r)); if (my !== run) return;
      if (!d.ok) throw 0;
      if (d.prev + d.open !== key) { key = d.prev + d.open; height = d.height; for (const w of workers) w.postMessage({ job: r }); }
      if (s.ok) { mat = s.maturity; diff = s.kawpow_difficulty; if (!s.phone_mining) { stop(); say(() => L.hard); return; } }
      // Сразу после блока сведения о сети ещё старые: срок неизвестен, берём полный.
      const left = s.height === d.height - 1 ? s.any_algo_at - Date.now() / 1000 : s.any_algo_at - s.time, h = height;
      say(d.open ? () => L.work(h) : () => L.wait(h, span(Math.max(5, left))));
    } catch { if (my !== run) return; key = ''; say(() => L.off); }
    timer = setTimeout(poll, 3000, my);
  }
  async function win(block) {
    const h = height, me = $('addr').value.trim().toUpperCase();
    log(h, () => L.sent(h));
    try { await rpc(block); } catch { /* судьбу блока покажет проверка ниже */ }
    for (let i = 0; i < 8; i++) {
      await new Promise(r => setTimeout(r, 2000));
      const b = await api('block/' + h).catch(() => ({}));
      if (b.ok) { const mine = b.miner === me; if (mine) $('found').textContent = ++found; const sum = String(b.reward).replace(/\.?0+$/, ''); log(h, () => mine ? L.won(h, sum, mat) : L.lost(h)); return; }
    }
    log(h, () => L.lost(h));
  }
  function draw() {
    const now = Date.now(); hashes = hashes.filter(x => now - x[0] < 10000);
    const secs = Math.max(1, Math.min(10, (now - (hashes[0]?.[0] || now)) / 1000)), rate = Math.round(hashes.reduce((s, x) => s + x[1], 0) / secs);
    $('rate').textContent = rate; $('eta').textContent = rate && diff ? '≈ ' + span(diff / rate) : '—';
  }
  const awake = async () => { try { lock = await navigator.wakeLock?.request('screen'); } catch { lock = null; } };
  async function start() {
    if (!wasm_bindgen.request($('addr').value.trim()).length) return say(() => L.bad);
    const my = ++run; key = ''; document.body.classList.add('on'); $('title').textContent = L.on; say(() => L.prep); awake();
    for (let part = 0; part < Number($('power').value); part++) {
      const w = new Worker('worker.js' + V);
      w.onmessage = ({ data: d }) => { if (d.block) win(d.block); else hashes.push([Date.now(), d.n]); };
      // Начало номеров случайное: два телефона с одним адресом не должны считать одно и то же.
      w.postMessage({ net, part: (crypto.getRandomValues(new Uint16Array(1))[0] & 0xffc0) | part & 0x3f }); workers.push(w);
    }
    poll(my);
  }
  function stop() { run++; clearTimeout(timer); workers.forEach(w => w.terminate()); workers = []; hashes = []; lock?.release(); lock = null; document.body.classList.remove('on'); $('title').textContent = L.start; say(() => L.idle); }
  const on = () => workers.length > 0;
  function texts() {
    document.documentElement.lang = lang; $('net').textContent = L.test; $('lang').textContent = lang === 'ru' ? 'EN' : 'RU'; $('title').textContent = on() ? L.on : L.start; $('go').setAttribute('aria-label', L.start);
    $('l1').textContent = L.rate; $('l2').textContent = L.eta; $('l3').textContent = L.found; $('la').textContent = L.addr; $('lp').textContent = L.power($('power').value, max); $('lj').textContent = L.log; if (!$('log').firstElementChild) $('log').textContent = L.empty; $('note').textContent = L.note;
    if (blocks) { $('blocks').hidden = false; $('blocks').href = blocks; $('blocks').textContent = L.blocks; } $('state').textContent = state();
  }
  $('power').max = max; $('power').value = Math.max(1, Math.floor(max / 2));
  $('power').oninput = () => { $('lp').textContent = L.power($('power').value, max); };
  $('power').onchange = $('addr').onchange = () => { if (on()) { stop(); start(); } };
  $('addr').value = decodeURIComponent(a0 || '');
  $('lang').onclick = () => { lang = lang === 'ru' ? 'en' : 'ru'; L = T[lang]; localStorage.setItem('lang', lang); texts(); };
  document.addEventListener('visibilitychange', () => { if (!document.hidden && on()) awake(); });
  setInterval(draw, 1000); texts();
  $('go').disabled = true;
  wasm_bindgen({ module_or_path: 'miner_bg.wasm' + V }).then(() => { $('go').disabled = false; $('go').onclick = () => on() ? stop() : start(); });
})();
