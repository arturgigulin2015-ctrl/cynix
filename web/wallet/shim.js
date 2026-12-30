// Вместо программы (Tauri) для экранов app.js: команды выполняет worker.js, файлы кошельков —
// в localStorage этого сайта, всегда зашифрованные (J-140, docs/WEB.md).
(() => {
  if (top !== self) { document.documentElement.remove(); return; } // чужая страница не должна показывать кошелёк внутри себя
  const C = window.CYNIX_WEB, has = p => Object.keys(localStorage).some(k => k.startsWith(p));
  // У каждой сети свои кошельки (J-152). Сеть не выбирали, а тестовый кошелёк здесь уже есть — остаёмся с ним.
  const MAIN = 'main:', picked = localStorage.getItem('net');
  const net = C.nets[picked] !== undefined ? picked : C.net === 'mainnet' && has(MAIN + 'file:') ? 'mainnet' : C.nets.testnet !== undefined && has('file:') ? 'testnet' : C.net;
  const own = net === 'mainnet' ? MAIN : '', KEY = own + 'file:', gateway = C.gateway = C.nets[net];
  C.mine = 'mining/?net=' + net; C.own = own; if (C.blocks && net !== C.net) C.blocks += '?net=' + net;
  // Основной кошелёк открывается и до запуска сети (J-154), но спрашивать сеть ещё не о чем.
  const early = net === 'mainnet' && C.launch > 0, OFFLINE = /^(status|create|create24|password2|restore|unlock2?|lock|address|wallets|wallet_\w+)( |$)/;
  if (early) C.blocks = C.mine = '';
  const NOT_YET = JSON.stringify({ ok: false, error: 'not_launched', text: '' });
  const pack = u => btoa(Array.from(u, c => String.fromCharCode(c)).join(''));
  const unpack = s => Uint8Array.from(atob(s), c => c.charCodeAt(0));
  const files = {};
  for (let i = 0; i < localStorage.length; i++) { const k = localStorage.key(i); if (k.startsWith(KEY)) files[k.slice(KEY.length)] = unpack(localStorage.getItem(k)); }

  const w = new Worker('worker.js' + new URL(document.currentScript.src).search), wait = new Map();
  let id = 0, broken = '';
  w.postMessage({ start: true, files, gateway: new URL(gateway || '.', location.href).href });
  w.onmessage = ({ data: m }) => {
    if (m.write) {
      // Приходит раньше ответа на команду, поэтому ошибка записи успевает попасть в ответ.
      try { if (m.data) localStorage.setItem(KEY + m.write, pack(m.data)); else localStorage.removeItem(KEY + m.write); } catch (e) { broken = 'браузер не сохранил файл: ' + e.message; }
      return;
    }
    const done = wait.get(m.id); wait.delete(m.id);
    if (broken) { done(JSON.stringify({ ok: false, error: 'io', text: broken })); broken = ''; } else done(m.out);
  };
  w.onerror = e => { for (const d of wait.values()) d(JSON.stringify({ ok: false, error: 'io', text: e.message || 'кошелёк не загрузился' })); wait.clear(); };
  // Другая вкладка изменила файл: без этого список кошельков затирался бы старым.
  addEventListener('storage', e => { if (e.key?.startsWith(KEY)) w.postMessage({ file: e.key.slice(KEY.length), data: e.newValue && unpack(e.newValue) }); });
  const run = (fn, ...args) => new Promise(r => { wait.set(++id, r); w.postMessage({ id, fn, args }); });

  const NO = JSON.stringify({ ok: false, error: 'not_in_browser', text: '' });
  let open = '';
  const cmds = {
    info: async () => JSON.stringify({ ...JSON.parse(await run('info', net)), ...(early ? { launch_time: C.launch } : {}), can_switch: Object.keys(C.nets).length > 1 }),
    set_network: ({ net }) => { localStorage.setItem('net', net); return '{"ok":true}'; },
    call: ({ prog, cmd }) => early && (prog !== 'wallet' || !OFFLINE.test(cmd)) ? NOT_YET : prog === 'wallet' ? run('call', cmd) : prog === 'node' && cmd === 'status' ? run('node_status', net) : NO,
    wallet_open: async ({ path }) => {
      open = path || localStorage.getItem(own + 'last') || 'wallet.nxcw';
      return JSON.stringify({ ...JSON.parse(await run('open', net, open)), path: open });
    },
    wallet_remember: () => localStorage.setItem(own + 'last', open),
    // Подарок к запуску (J-153): новый кошелёк основной сети со своим файлом (J-156).
    // Сайт после запуска сам начнёт с основной сети (выше, `net`).
    gift_save: ({ title, address, file, data }) => {
      let name = file;
      for (let n = 2; localStorage.getItem(MAIN + 'file:' + name) !== null; n++) name = file.replace(/\.nxcw$/, `-${n}.nxcw`);
      const list = MAIN + 'file:wallets.txt';
      const was = localStorage.getItem(list), text = was ? new TextDecoder().decode(unpack(was)) : '';
      localStorage.setItem(MAIN + 'file:' + name, pack(Uint8Array.from(data.match(/../g), h => parseInt(h, 16))));
      localStorage.setItem(list, pack(new TextEncoder().encode(`${text}${title}\t${address}\t1\t${name}\n`)));
      localStorage.setItem(MAIN + 'last', name);
      return name;
    },
    // Кошельки другой сети — чтобы они были видны в том же списке (J-154). Строки — как в `registry.rs`.
    other_wallets: () => {
      const other = net === 'mainnet' ? 'testnet' : 'mainnet', raw = localStorage.getItem((other === 'mainnet' ? MAIN : '') + 'file:wallets.txt');
      if (C.nets[other] === undefined || !raw) return [];
      return new TextDecoder().decode(unpack(raw)).split('\n').map(l => l.split('\t')).filter(f => f.length >= 4).map(([name, address, , path]) => ({ name, address, path, net: other }));
    },
    open_other: ({ net, path }) => { localStorage.setItem((net === 'mainnet' ? MAIN : '') + 'last', path); localStorage.setItem('net', net); location.reload(); },
    file_get: ({ path, main }) => new Blob([unpack(localStorage.getItem((main ? MAIN + 'file:' : KEY) + path))], { type: 'application/octet-stream' }),
    file_put: async ({ name, data }) => {
      const u = new Uint8Array(data);
      if (u.length > 4096 || await run('is_wallet_file', u) !== true) return { ok: false };
      const text = pack(u);
      // То же имя с другим содержимым — это другой кошелёк, его не затираем.
      let path = name;
      for (let n = 2; ; n++) {
        const was = localStorage.getItem(KEY + path);
        if (was === text) return { ok: true, path };
        if (was === null) break;
        path = name.replace(/\.nxcw$/, `-${n}.nxcw`);
      }
      localStorage.setItem(KEY + path, text); w.postMessage({ file: path, data: u });
      return { ok: true, path };
    },
  };
  window.__TAURI__ = { core: { invoke: async (c, a) => cmds[c] ? cmds[c](a || {}) : false } };
})();
