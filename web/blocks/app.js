// Сайт с блоками (J-141, docs/WEB.md): показывает готовые ответы шлюза (`/api`), сам ничего не считает.
(async () => {
  const { nets, net: usual, wallet } = window.CYNIX_BLOCKS, asked = new URLSearchParams(location.search).get('net');
  const net = nets[asked] !== undefined ? asked : usual, gateway = nets[net]; // сеть — в адресе: ссылкой можно поделиться (J-152)
  const I = await window.CYNIX_LANG('blocks', '', () => { texts(); show(true); });
  const $ = id => document.getElementById(id);
  const esc = s => String(s ?? '').replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);

  const when = s => new Date(s * 1000).toLocaleString(I.code);
  function ago(s) {
    const d = Math.max(0, Math.floor(Date.now() / 1000) - s), [n, u] = d < 60 ? [d, 0] : d < 3600 ? [Math.floor(d / 60), 1] : d < 172800 ? [Math.floor(d / 3600), 2] : [Math.floor(d / 86400), 3];
    return I.f(I.t.ago[u], n);
  }
  const kind = k => esc(I.kinds[k] || k);
  const link = (to, text, cls = 'mono') => `<a class="${cls}" href="#/${to}">${esc(text)}</a>`;
  const ICON = {
    cube: '<path d="M12 2l9 5v10l-9 5-9-5V7zM3 7l9 5 9-5M12 12v10"/>', clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>', day: '<path d="M4 20V10M10 20V4M16 20v-7M22 20H2"/>', swap: '<path d="M4 8h15l-4-4M20 16H5l4 4"/>',
    copy: '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V5a1 1 0 011-1h9"/>', star: '<path d="M14 4l6 6M4 20l9-9M13 3c3 0 6 1 8 3-2-1-5-1-7 1"/>', gear: '<circle cx="12" cy="12" r="3"/><path d="M12 2v4M12 18v4M2 12h4M18 12h4"/>',
  };
  const ic = (n, s = 18) => `<svg width="${s}" height="${s}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICON[n]}</svg>`;
  const icOf = k => ic(k === 'reward' ? 'star' : ['transfer', 'in', 'out', 'self'].includes(k) ? 'swap' : 'gear', 16);
  const copy = v => `<button class="copy" data-copy="${esc(v)}" title="${I.t.copy}" aria-label="${I.t.copy}">${ic('copy', 14)}</button>`;
  const full = v => `<span class="mono">${esc(v)}</span>${copy(v)}`;
  const short = s => s.length > 18 ? `${s.slice(0, 8)}…${s.slice(-6)}` : s;
  const addr = (a, full) => a ? link('address/' + a, full ? a : short(a)) : '';
  // «5.00000000» → «5»: лишние нули в конце строки, сама сумма не меняется.
  const nxc = s => `${esc((String(s).replace(/\.?0+$/, '') || '0').replace(/^\d+/, n => n.replace(/\B(?=(\d{3})+$)/g, '\u00a0')))} NXC`;
  const has = s => s !== undefined && !/^0(\.0*)?$/.test(s);
  const algo = b => b.algo === 'light' ? `<span title="${I.t.lighth}">${I.t.light}</span>` : esc(b.algo);
  const dl = rows => `<dl>${rows.filter(r => r && r[1]).map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`).join('')}</dl>`;
  const pager = (path, next, inner) => `<div class="nav">${inner ? link(path, I.t.newer, '') : '<span></span>'}${next ? link(`${path}?${next}`, I.t.older, '') : ''}</div>`;

  async function get(path) {
    let r; try { r = await fetch(new URL('api/' + path, new URL(gateway || '.', location.href))); } catch { return { ok: false, error: 'offline' }; }
    if (r.status === 429) return { ok: false, error: 'many' };
    return r.json().catch(() => ({ ok: false, error: 'offline' }));
  }
  const fail = r => r.error === 'not_found' ? card(I.t.nf, I.t.nfh) : r.error === 'bad_address' ? card(I.t.nf, I.t.badaddr) : r.error === 'many' ? card(I.t.many, '') : card(I.t.off, I.t.offh);
  const card = (h, t) => `<div class="card"><h2>${h}</h2><div class="mu">${t}</div></div>`;

  async function startsAt() { const s = await get('status'); return s.ok && s.launch_time * 1000 > Date.now() ? `<div class="card ac">${I.f(I.t.starts, when(s.launch_time))}</div>` : ''; }
  async function home(before) {
    const r = await get('blocks?before=' + (before || 0)); if (!r.ok) return fail(r);
    const stat = (i, k, v) => `<div class="card stat"><span class="chip">${ic(i, 20)}</span><div><span class="mu sm">${k}</span><b>${v}</b></div></div>`;
    const list = `<div class="card"><h2>${I.t.blocks}</h2>${r.items.map(b => `<a class="row b" href="#/block/${b.height}"><span class="cube${b.miner ? '' : ' l'}">${ic('cube', 18)}</span><span><b class="ac">${b.height.toLocaleString(I.code)}</b><br><span class="mu sm" title="${esc(when(b.time))}">${ago(b.time)}</span></span><span class="num"><span class="tag${b.miner ? '' : ' l'}" ${b.miner ? '' : `title="${I.t.lighth}"`}>${b.miner ? esc(b.algo) : I.t.light}</span><br><span class="mu sm">${I.f(I.t.ops, b.txs)}</span></span></a>`).join('')}
     ${pager('', r.next, before)}</div>`;
    if (before) return list;
    return `<div class="stats">${stat('cube', I.t.height, r.height.toLocaleString(I.code))}${stat('clock', I.t.last, r.time ? ago(r.time) : '—')}${stat('day', I.t.day, r.day_blocks.toLocaleString(I.code))}${stat('swap', I.t.daytx, r.day_txs.toLocaleString(I.code))}</div>
     ${r.height ? '' : await startsAt()}${r.indexed < r.height ? `<div class="card ac">${I.f(I.t.reading, r.indexed, r.height)}</div>` : ''}
     <div class="two">${list}<div class="card"><h2>${I.t.recent}</h2>${r.recent.map(t => `<a class="row b" href="#/tx/${esc(t.id)}"><span class="cube l">${icOf(t.kind)}</span><span><b>${kind(t.kind)}</b><br><span class="mu sm mono">${t.to ? `${esc(short(t.from))} → ${esc(short(t.to))}` : esc(short(t.from))}</span></span><span class="num"><b>${has(t.amount) ? nxc(t.amount) : ''}</b><br><span class="mu sm">${ago(t.time)}</span></span></a>`).join('') || `<div class="mu">${I.t.none}</div>`}</div></div>`;
  }
  const party = t => t.from && t.to ? `${addr(t.from)} → ${addr(t.to)}` : addr(t.to || t.from);
  async function block(id, from) {
    const b = await get(`block/${encodeURIComponent(id)}?from=${from || 0}`); if (!b.ok) return fail(b);
    return `<div class="card"><h1><span class="cube">${ic('cube', 18)}</span>${I.t.block} ${b.height}</h1>${dl([
      [I.t.time, `${esc(when(b.time))} <span class="mu">· ${ago(b.time)}</span>`], [I.t.conf, b.tip - b.height + 1], [I.t.algo, algo(b)],
      b.miner && [I.t.miner, addr(b.miner, true)], b.miner && [I.t.reward, nxc(b.reward)], [I.t.size, `${b.size.toLocaleString(I.code)} ${I.t.bytes}`],
      [I.t.hash, full(b.hash)], [I.t.prev, b.height > 1 ? link('block/' + b.prev, b.prev) : `<span class="mono">${esc(b.prev)}</span>`]])}
      <div class="nav">${b.height > 1 ? link('block/' + (b.height - 1), '← ' + (b.height - 1), '') : '<span></span>'}${b.height < b.tip ? link('block/' + (b.height + 1), (b.height + 1) + ' →', '') : ''}</div></div>
     <div class="card"><h2>${I.f(I.t.ops, b.txs)}</h2>${b.items.map(t => `<div class="row t">${link('tx/' + t.id, I.kinds[t.kind] || t.kind, '')}<span class="sm">${party(t)}</span><span class="num">${has(t.amount) ? nxc(t.amount) : ''}</span></div>`).join('')}
     ${pager('block/' + b.height, b.next, from)}</div>`;
  }
  async function tx(id) {
    const t = await get('tx/' + encodeURIComponent(id)); if (!t.ok) return fail(t);
    return `<div class="card"><h1><span class="cube l">${icOf(t.kind)}</span>${kind(t.kind)}</h1>${has(t.amount) ? `<div class="big">${nxc(t.amount)}</div><br>` : ''}${dl([
      t.from && [I.t.from, addr(t.from, true) + copy(t.from)], t.to && [I.t.to, addr(t.to, true) + copy(t.to)], t.kind !== 'reward' && [I.t.fee, nxc(t.fee)], t.memo && [I.t.memo, esc(t.memo)],
      [I.t.block, link('block/' + t.height, t.height, '')], [I.t.conf, `<span class="ok">${t.tip - t.height + 1}</span>`], [I.t.time, `${esc(when(t.time))} <span class="mu">· ${ago(t.time)}</span>`], [I.t.size, `${t.size} ${I.t.bytes}`], [I.t.hash, full(t.id)]])}</div>`;
  }
  async function address(a, before) {
    const r = await get(`address/${encodeURIComponent(a)}?before=${before || 0}`); if (!r.ok) return fail(r);
    const plus = { in: '+', reward: '+', out: '−' };
    return `<div class="card"><h1>${I.t.address}</h1><div>${full(r.address)}</div><br><div class="mu sm">${I.t.balance}</div><div class="big">${nxc(r.balance)}</div>${has(r.maturing) ? `<div class="mu sm">${I.t.maturing}: ${nxc(r.maturing)}</div>` : ''}</div>
     <div class="card"><h2>${I.t.history}</h2>${r.items.map(t => `<div class="row t"><span>${t.height ? link('tx/' + t.id, I.kinds[t.kind] || t.kind, '') : kind(t.kind)}<br><span class="mu sm">${t.height ? esc(when(t.time)) : I.t.pending}</span></span><span class="sm">${addr(t.peer)}</span><span class="num ${plus[t.kind] === '+' ? 'ok' : ''}">${has(t.amount) ? (plus[t.kind] || '') + nxc(t.amount) : ''}</span></div>`).join('') || `<div class="mu">${I.t.none}</div>`}
     ${pager('address/' + r.address, r.next, before)}</div>`;
  }

  // Описание API: примеры берём из настоящих данных, чтобы каждая ссылка открывалась.
  async function api() {
    const b = await get('blocks'), base = new URL('api/', new URL(gateway || '.', location.href)).href, here = location.href.split('#')[0];
    const tx = b.ok && b.recent[0], ex = { status: 'status', supply: 'supply', blocks: 'blocks?before=0', block: 'block/' + (b.ok ? b.height : 1), tx: 'tx/' + (tx ? tx.id : '…'), address: 'address/' + (tx ? tx.from : 'M1…') };
    const shape = { status: 'status', supply: 'supply', blocks: 'blocks?before=0', block: 'block/{number|hash}', tx: 'tx/{hash}', address: 'address/{M1…}?before=0' };
    return `<div class="card"><h1>${I.t.apih}</h1><p>${I.t.apit}</p><p>${full(base)}</p>${Object.keys(shape).map(k => `<div class="row ep"><a class="mono" href="${esc(base + ex[k])}" target="_blank" rel="noopener">GET ${esc(shape[k])}</a><span class="mu">${I.t.apid[k]}</span></div>`).join('')}</div>
     <div class="card"><h2>${I.t.apil}</h2><p class="mu">${I.t.apilt}</p>${['tx/{hash}', 'block/{number|hash}', 'address/{M1…}'].map(x => `<div class="row ep">${full(here + '#/' + x)}</div>`).join('')}</div>
     <div class="card"><ul>${[...I.t.apin, ...net === 'mainnet' ? [] : [I.t.apitest]].map(x => `<li>${x}</li>`).join('')}</ul></div>`;
  }

  let turn = 0, timer = 0;
  async function show(quiet) {
    clearTimeout(timer);
    const my = ++turn, [path, q] = location.hash.replace(/^#\/?/, '').split('?'), [what, arg] = path.split('/'), n = Number(q) || 0;
    if (!quiet) { $('page').style.opacity = .5; scrollTo(0, 0); }
    const html = await (what === 'block' ? block(arg, n) : what === 'tx' ? tx(arg) : what === 'address' ? address(arg, n) : what === 'api' ? api() : home(n));
    if (my !== turn) return; // уже открыли другую страницу
    $('page').innerHTML = html; $('page').style.opacity = '';
    document.body.classList.toggle('inner', !!what);
    if (!n && what !== 'api') timer = setTimeout(() => document.hidden ? document.addEventListener('visibilitychange', () => show(true), { once: true }) : show(true), 10000);
  }
  $('search').onsubmit = async e => {
    e.preventDefault();
    const v = $('q').value.trim().replace(/^#/, ''), num = v.replace(/[\s,.]/g, ''); if (!v) return;
    let to = 'tx/' + encodeURIComponent(v);
    if (/^\d{1,15}$/.test(num)) to = 'block/' + num;
    else if (/^M1/i.test(v)) to = 'address/' + encodeURIComponent(v);
    else if (/^[0-9a-f]{64}$/i.test(v) && (await get('block/' + v)).ok) to = 'block/' + v.toLowerCase();
    if (location.hash === '#/' + to) show(); else location.hash = '#/' + to;
    $('q').blur();
  };
  function texts() {
    $('q').placeholder = I.t.search; $('find').textContent = I.t.find; $('title').textContent = I.t.title;
    $('foot').innerHTML = `<a href="#/api">API</a><a href="https://github.com/arturgigulin2015-ctrl/cynix" target="_blank" rel="noopener">${I.t.code}</a>${wallet ? `<a href="${esc(wallet)}">${I.t.wallet}</a>` : ''}`;
    $('net').innerHTML = Object.keys(nets).length > 1 ? ['mainnet', 'testnet'].map(n => `<a href="${n === usual ? './' : '?net=' + n}"${n === net ? ' class="on" aria-current="true"' : ''}>${n === 'mainnet' ? I.t.main : I.t.testshort}</a>`).join('') : esc(net === 'mainnet' ? I.t.main : I.t.test); $('net').classList.toggle('nets', Object.keys(nets).length > 1);
    if (wallet) { $('wallet').hidden = false; $('wallet').href = wallet; $('wallet').textContent = I.t.wallet; }
  }
  const light = on => { document.documentElement.classList.toggle('light', on); localStorage.setItem('theme', on ? 'light' : 'dark'); };
  light(localStorage.getItem('theme') === 'light');
  $('theme').onclick = () => light(!document.documentElement.classList.contains('light'));
  document.addEventListener('click', async e => {
    const b = e.target.closest('[data-copy]'); if (!b) return;
    e.preventDefault(); await navigator.clipboard?.writeText(b.dataset.copy).catch(() => {}); b.textContent = I.t.copied; setTimeout(() => { b.innerHTML = ic('copy', 14); }, 1200);
  });
  addEventListener('hashchange', () => show());
  texts(); show();
})();
