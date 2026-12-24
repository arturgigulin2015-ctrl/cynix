// Вместо программы (Tauri) для экранов app.js: команды выполняет worker.js, файлы кошельков —
// в localStorage этого сайта, всегда зашифрованные (J-140, docs/WEB.md).
(() => {
  if (top !== self) { document.documentElement.remove(); return; } // чужая страница не должна показывать кошелёк внутри себя
  const { net, gateway } = window.CYNIX_WEB, KEY = 'file:';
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
      try { localStorage.setItem(KEY + m.write, pack(m.data)); } catch (e) { broken = 'браузер не сохранил файл: ' + e.message; }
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
    info: () => run('info', net),
    call: ({ prog, cmd }) => prog === 'wallet' ? run('call', cmd) : prog === 'node' && cmd === 'status' ? run('node_status', net) : NO,
    wallet_open: async ({ path }) => {
      open = path || localStorage.getItem('last') || 'wallet.nxcw';
      return JSON.stringify({ ...JSON.parse(await run('open', net, open)), path: open });
    },
    wallet_remember: () => localStorage.setItem('last', open),
    file_get: ({ path }) => new Blob([unpack(localStorage.getItem(KEY + path))], { type: 'application/octet-stream' }),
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
