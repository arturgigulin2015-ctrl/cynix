// Экраны окна Cynix. Окно ничего не считает и не подписывает: только шлёт команды `--app`
// программам (docs/APP.md) и показывает готовые строки из ответов (J-049).
// Вид — по наброскам docs/design/*.html. Сборка: `npm run build` → ui/app.js.
const invoke = window.__TAURI__.core.invoke;
/** Кошелёк на сайте (J-140, web/wallet): те же экраны без узла и майнинга; команды выполняет `shim.js`. */
const WEB = window.CYNIX_WEB;
async function call(prog, cmd) {
    try {
        return JSON.parse(await invoke('call', { prog, cmd }));
    }
    catch (e) {
        return { ok: false, text: String(e) };
    }
}
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);
const short = (a) => a && a.length > 12 ? `${a.slice(0, 6)}…${a.slice(-4)}` : a || '';
const COLORS = ['#f28c28', '#8957e5', '#2ea043', '#1f6fd1', '#d63384', '#0aa2c0'];
function avatar(name, addr, size) {
    const pic = addr ? localStorage.getItem('avatar:' + addr.toUpperCase()) : null;
    if (pic)
        return `<img class="av" src="${pic}" style="width:${size}px;height:${size}px;object-fit:cover">`;
    let h = 0;
    for (const c of addr)
        h = (h * 31 + c.charCodeAt(0)) % 997;
    const letter = (name || '?').trim().charAt(0).toUpperCase() || '?';
    return `<div class="av" style="width:${size}px;height:${size}px;font-size:${size * 0.42 | 0}px;background:${COLORS[h % COLORS.length]}">${esc(letter)}</div>`;
}
let toastTimer = 0;
function toast(t) {
    $('toast').innerHTML = `<div class="toast">${esc(t)}</div>`;
    clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => $('toast').innerHTML = '', 3000);
}
function shake(el) { if (!el)
    return; el.classList.remove('shake'); void el.offsetWidth; el.classList.add('shake'); }
// ---------- переводы (J-095, ui/locales/README.md) ----------
/** Словарь выбранного языка: ключ → текст. Загружается один раз при запуске или смене языка. */
let dict = new Map();
let langs = [], curLang = 'en-US';
/** Номер сборки сайта (`?v=…`): со старым словарём новые надписи показывались бы ключами. */
const BUILD = new URL(import.meta.url).search;
const lang = () => curLang;
/** Текст по ключу; `{0}`, `{1}`… — подстановки. Нет ключа — показываем сам ключ (сразу видно, что забыли). */
function t(key, ...args) {
    const s = dict.get(key);
    if (s === undefined)
        return key;
    return args.length ? s.replace(/\{(\d)\}/g, (_, i) => String(args[Number(i)] ?? '')) : s;
}
async function loadLang(code) {
    const reg = await fetch('locales/languages.json' + BUILD).then(r => r.json()).catch(() => ({ default_locale: 'en-US', languages: [] }));
    langs = reg.languages || [];
    if (!langs.some(l => l.code === code))
        code = reg.default_locale || 'en-US';
    const data = await fetch(`locales/${code}.json${BUILD}`).then(r => r.json()).catch(() => ({}));
    dict = new Map(Object.entries(data));
    curLang = code;
    document.documentElement.lang = code;
}
async function setLang(code) {
    await loadLang(code);
    localStorage.setItem('lang', code);
    renderNav();
    renderBar();
    call('node', `lang ${curLang}`);
    if (S.address) {
        renderWho();
        go(S.page);
    }
}
const langPick = () => `<button type="button" class="gh lang" id="lang" aria-haspopup="dialog" aria-label="${t('LANGUAGE')}">${ic('globe', 16)}<span>${esc(langs.find(l => l.code === curLang)?.native_name ?? curLang)}</span>${ic('chev', 14)}</button>`;
/** Кнопка языка: на телефоне список выезжает снизу, на компьютере — окошко посередине.
 * `after` — нарисовать экран заново, если он не из меню (вход). */
function bindLang(after) {
    const el = document.getElementById('lang');
    if (!el)
        return;
    el.onclick = () => {
        modal(`<div class="h">${t('LANGUAGE')}</div><div class="langs">${langs.map(l => `<button type="button" lang="${esc(l.code)}" data-lang="${esc(l.code)}"${l.code === curLang ? ' class="on" aria-current="true"' : ''}><span>${esc(l.native_name)}</span>${l.code === curLang ? ic('tick', 18) : ''}</button>`).join('')}</div>`);
        $('mback').classList.add('sheet');
        $('mbox').onkeydown = e => { if (e.key === 'Escape') {
            closeModal();
            el.focus();
        } };
        $('mbox').querySelectorAll('[data-lang]').forEach(b => b.onclick = async () => {
            closeModal();
            if (b.dataset.lang !== curLang) {
                await setLang(b.dataset.lang);
                after?.();
            }
        });
        $('mbox').querySelector('.on')?.focus({ preventScroll: true });
    };
}
/** Текст ошибки программы. Программы пишут по-русски, поэтому на других языках — только её код. */
const why = (r) => curLang === 'ru' && r.text ? r.text : t('ERR_GENERIC') + (r.error ? ` (${r.error})` : '');
// ---------- прокрутка цифр (J-095) ----------
/** Поменять число в `el` на `text`: меняются только цифры, которые стали другими, — они
 * прокручиваются (сверху «приезжают» новые). Только transform — дёшево даже на слабом компьютере.
 * Окно ничего не считает: сравниваются строки, которые прислал кошелёк. */
function roll(el, text) {
    const old = el.dataset.v ?? '';
    el.dataset.v = text;
    const plain = (s) => { const [i, f] = s.split('.'); return `${esc(i)}${f !== undefined ? `<span class="frac">.${esc(f)}</span>` : ''}`; };
    if (!old || old === text || matchMedia('(prefers-reduced-motion: reduce)').matches) {
        el.innerHTML = plain(text);
        return;
    }
    // Выравниваем по точке: целые части — справа, дробные — слева.
    const [oi, of = ''] = old.split('.'), [ni, nf = ''] = text.split('.');
    const w = Math.max(oi.length, ni.length), fw = Math.max(of.length, nf.length);
    const dot = old.includes('.') || text.includes('.') ? '.' : '';
    const o = oi.padStart(w, ' ') + dot + of.padEnd(fw, ' '), n = ni.padStart(w, ' ') + dot + nf.padEnd(fw, ' ');
    const up = Number(text.replace(/[^\d.]/g, '')) >= Number(old.replace(/[^\d.]/g, ''));
    let html = '', frac = false, k = 0;
    for (let i = 0; i < n.length; i++) {
        const a = o[i], b = n[i];
        if (b === '.') {
            frac = true;
            html += `<span class="frac">.`;
            continue;
        }
        if (b === ' ' && a === ' ')
            continue;
        if (a === b || !/\d/.test(b)) {
            html += esc(b);
            continue;
        }
        // Столбик цифр: при росте новые сверху и лента едет вниз, при уменьшении — наоборот.
        const from = /\d/.test(a) ? Number(a) : 0, to = Number(b);
        const steps = [];
        let d = from;
        for (;;) {
            steps.push(d);
            if (d === to)
                break;
            d = up ? (d + 1) % 10 : (d + 9) % 10;
        }
        const list = up ? steps.reverse() : steps;
        const shift = (list.length - 1) * 100 / list.length;
        html += `<span class="rc"><span class="rl" style="--n:${list.length};transform:translateY(${up ? -shift : 0}%);--to:translateY(${up ? 0 : -shift}%);transition-delay:${(k++) * 35}ms">${list.map(x => `<span>${x}</span>`).join('')}</span><span class="rg">${b}</span></span>`;
    }
    if (frac)
        html += '</span>';
    el.innerHTML = html;
    void el.offsetWidth;
    el.querySelectorAll('.rl').forEach(l => { l.style.transform = getComputedStyle(l).getPropertyValue('--to'); });
    clearTimeout(Number(el.dataset.t || 0));
    el.dataset.t = String(window.setTimeout(() => { el.innerHTML = plain(text); }, 1200));
}
// ---------- состояние ----------
const S = {
    info: {}, wallets: [], name: '', address: '',
    balance: {}, node: {}, miner: {},
    page: 'wallet', earn: true, sending: false, openPath: '',
    recent: [], histErr: '', histHeight: 0,
};
// ---------- тема ----------
/** Тема окна; вместе с ней меняется и значок программы (`app_icon`, J-129). */
function setTheme(t) {
    document.body.classList.remove('dark', 'light');
    document.body.classList.add(t);
    localStorage.setItem('theme', t);
    invoke('app_icon', { light: t === 'light' }).catch(() => { });
}
setTheme(localStorage.getItem('theme') || 'dark');
// ---------- вход ----------
/** `redraw` — экран, где ещё ничего не введено: на нём можно сменить язык. */
function lockBox(html, redraw) { document.body.classList.add('locked'); $('lock').innerHTML = `<div class="box" id="box">${html}${S.info.ok ? `<div class="locknet">${netTabs()}${redraw ? langPick() : ''}</div>` : ''}</div>`; bindNetTabs(); if (redraw)
    bindLang(redraw); addEyes($('lock')); }
/** Кнопка «показать пароль» у каждого поля пароля (J-117, как `--show-passwords` у кошелька). */
function addEyes(root) {
    root.querySelectorAll('input[type=password]').forEach(inp => {
        if (inp.parentElement?.classList.contains('pwbox'))
            return;
        const box = document.createElement('div');
        box.className = 'pwbox';
        inp.replaceWith(box);
        box.appendChild(inp);
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'eye';
        b.tabIndex = -1;
        b.title = t('SHOW_PASSWORD');
        b.innerHTML = ic('eye', 16);
        b.onclick = () => { const show = inp.type === 'password'; inp.type = show ? 'text' : 'password'; b.innerHTML = ic(show ? 'eyeoff' : 'eye', 16); b.title = t(show ? 'HIDE_PASSWORD' : 'SHOW_PASSWORD'); inp.focus(); };
        box.appendChild(b);
    });
}
function walletErr(r) {
    const m = { bad_password: 'ERR_BAD_PASSWORD', weak_password: 'ERR_WEAK_PASSWORD', file_exists: 'ERR_FILE_EXISTS',
        bad_words: 'ERR_BAD_WORDS', no_file: 'ERR_NO_FILE', node_offline: 'ERR_NODE_OFFLINE', wallet_used: 'ERR_WALLET_USED' };
    return r.error === 'not_launched' ? launchNote() : m[r.error] ? t(m[r.error]) : why(r);
}
/** Кошельки другой сети в общем списке (только сайт, J-154): щелчок переключает сеть и открывает кошелёк. */
let others = [];
const otherRows = () => others.map((w, i) => `<div class="wr" data-o="${i}">${avatar(w.name, w.address, 32)}<div><div>${esc(w.name || t('NO_NAME'))}</div><div class="mu sm">${esc(short(w.address))}</div></div><span class="sm ac" style="margin-left:auto">${t(w.net === 'mainnet' ? 'NET_MAIN' : 'NET_TEST')}</span></div>`).join('');
function bindOthers() { document.querySelectorAll('[data-o]').forEach(el => el.onclick = () => { const w = others[Number(el.dataset.o)]; if (S.sending)
    return toast(t('WAIT_TRANSFER')); invoke('open_other', { net: w.net, path: w.path }); }); }
async function loadWallets() { if (WEB)
    others = await invoke('other_wallets'); const r = await call('wallet', 'wallets'); S.wallets = r.ok ? r.wallets || [] : []; }
/** Открытый кошелёк в списке: по отметке программы (после пароля) или по пути файла (до пароля). */
const isCurrent = (w) => w.current === true || w.current === 'true' || (!!S.openPath && w.path === S.openPath);
function current() { return S.wallets.find(isCurrent); }
/** Тестовая / основная сеть: у каждой свои кошельки, цепь и папка. */
const isMain = () => S.info.network === 'mainnet';
const netName = () => isMain() ? t('NET_MAIN') : S.info.network === 'testnet' ? t('NET_TEST') : String(S.info.network || '').toUpperCase();
function netTabs() {
    if (!yes(S.info.can_switch))
        return `<b>${esc(netName())}</b>`;
    return `<div class="tabs nets"><span class="${isMain() ? '' : 'on'}" data-net="testnet">${t('NET_TEST')}</span><span class="${isMain() ? 'on' : ''}" data-net="mainnet">${t('NET_MAIN')}</span></div>`;
}
function bindNetTabs() {
    document.querySelectorAll('[data-net]').forEach(el => el.onclick = () => { if (el.dataset.net !== S.info.network)
        askNetwork(el.dataset.net); });
}
/** Почему в основной сети пока нельзя майнить и переводить; пусто — сеть работает. */
function launchNote() {
    if (yes(S.info.launched))
        return '';
    const at = Number(S.info.launch_time);
    return at ? t('NET_LAUNCH_AT', new Date(at * 1000).toLocaleString(lang())) : t('NET_NOT_LAUNCHED');
}
function askNetwork(net) {
    if (S.sending)
        return toast(t('WAIT_TRANSFER'));
    const main = net === 'mainnet';
    modal(`<div class="h" style="margin-bottom:10px">${t(main ? 'NET_TO_MAIN' : 'NET_TO_TEST')}</div><div class="mu">${t(main ? 'NET_TO_MAIN_HINT' : 'NET_TO_TEST_HINT')}</div>
   ${isOn(S.miner) ? `<div class="mu" style="margin-top:8px">${t('NET_STOPS_MINING')}</div>` : ''}<div class="err" id="neterr"></div>
   <div style="display:flex;gap:8px;justify-content:flex-end;margin-top:14px"><button class="gh" id="netno">${t('CANCEL')}</button><button class="btn" id="netyes">${t('NET_SWITCH')}</button></div>`);
    $('netno').onclick = closeModal;
    $('netyes').onclick = async () => {
        const b = $('netyes');
        b.disabled = true;
        b.textContent = t('NET_SWITCHING');
        const r = JSON.parse(await invoke('set_network', { net }));
        if (r.ok)
            return location.reload();
        b.disabled = false;
        b.textContent = t('NET_SWITCH');
        $('neterr').textContent = why(r);
    };
}
async function start() {
    S.info = JSON.parse(await invoke('info'));
    if (!S.info.ok)
        return lockBox(`<div class="h bad">${t('START_FAILED')}</div><p class="mu">${esc(S.info.text)}</p><p class="sm mu">${t('START_FAILED_HINT')}</p>`);
    renderBar();
    poll();
    setInterval(poll, 3000);
    call('node', `lang ${curLang}`);
    const st = JSON.parse(await invoke('wallet_open', { path: '' }));
    S.openPath = st.path || '';
    await loadWallets();
    if (st.ok && st.file === true)
        return showPassword();
    showList();
}
function showPassword(error = '') {
    const w = current();
    S.name = w?.name || t('WALLET_DEFAULT_NAME');
    const addr = w?.address || '';
    lockBox(`<div style="display:flex;flex-direction:column;align-items:center;gap:6px;margin-bottom:16px">
    ${avatar(S.name, addr, 64)}<div style="font-size:16px;font-weight:500">${esc(S.name)}</div><div class="mu sm">${esc(short(addr))}</div></div>
   <input class="inp" id="pass" type="password" placeholder="${t('PASSWORD')}" autofocus>
   <div class="err" id="err">${esc(error)}</div>
   <button class="btn" style="width:100%" id="go">${t('LOGIN')}</button>
   <div style="display:flex;justify-content:space-between;margin-top:14px"><span class="lk" id="other">${t('OTHER_WALLET')}</span><span class="lk" id="forgot">${t('FORGOT_PASSWORD')}</span></div>`, () => showPassword());
    const go = async () => {
        const p = $('pass').value;
        if (!p)
            return;
        $('go').disabled = true;
        const r = await call('wallet', `unlock ${p}`);
        if (r.ok)
            return entered(r.address, false);
        if (r.error === 'second_password')
            return showSecondPassword();
        $('go').disabled = false;
        $('err').textContent = walletErr(r);
        shake($('box'));
    };
    $('go').onclick = go;
    $('pass').onkeydown = e => { if (e.key === 'Enter')
        go(); };
    $('other').onclick = showList;
    $('forgot').onclick = () => showRestore();
    $('pass').focus();
}
/** Кошелёк, которому нужны оба пароля (J-109): после первого — второй (`unlock2`). */
function showSecondPassword() {
    lockBox(`<div style="font-weight:500;margin-bottom:6px">${t('SECOND_PASSWORD')}</div>
   <div class="mu sm" style="margin-bottom:10px">${t('SECOND_PASSWORD_HINT')}</div>
   <input class="inp" id="pass2" type="password" placeholder="${t('SECOND_PASSWORD')}">
   <div class="err" id="err"></div>
   <button class="btn" style="width:100%" id="go">${t('LOGIN')}</button>
   <div style="margin-top:12px"><span class="lk" id="back">${t('BACK')}</span></div>`);
    const go = async () => {
        const p = $('pass2').value;
        if (!p)
            return;
        $('go').disabled = true;
        const r = await call('wallet', `unlock2 ${p}`);
        if (r.ok)
            return entered(r.address, false);
        // Неверен первый или второй — начать с первого заново.
        showPassword(r.error === 'bad_password' ? t('ERR_BAD_PASSWORDS') : walletErr(r));
    };
    $('go').onclick = go;
    $('pass2').onkeydown = e => { if (e.key === 'Enter')
        go(); };
    $('back').onclick = () => showPassword();
    $('pass2').focus();
}
function showList() {
    if (WEB)
        document.body.classList.toggle('hasw', S.wallets.length > 0);
    const rows = S.wallets.filter(w => w.exists !== false && w.exists !== 'false').map((w, i) => `<div class="wr" data-i="${i}">${avatar(w.name, w.address, 32)}<div><div>${esc(w.name || t('NO_NAME'))}</div><div class="mu sm">${esc(short(w.address))}</div></div></div>`).join('');
    lockBox(`${WEB ? webIntro() : ''}<div style="font-weight:500;margin-bottom:10px">${t(WEB ? 'WEB_WALLETS_HERE' : 'WALLETS_ON_DEVICE')}</div>
   ${rows + otherRows() || `<div class="mu sm" style="margin-bottom:8px">${t('NO_WALLETS')}</div>`}
   <div style="border-top:1px solid var(--line);margin:10px 0"></div>
   <div class="wr" id="new"><span class="ac">＋</span>${t('CREATE_NEW')}</div>
   <div class="wr" id="rest"><span class="ac">⚿</span>${t('RESTORE_WORDS')}</div>
   <div class="wr" id="file"><span class="ac">▤</span>${t('OPEN_FILE')}</div>`, showList);
    document.querySelectorAll('#box .wr[data-i]').forEach(el => el.onclick = () => openPath(S.wallets[Number(el.dataset.i)].path));
    bindOthers();
    $('new').onclick = () => showCreate();
    $('rest').onclick = () => showRestore();
    $('file').onclick = WEB ? webPickFile : showFile;
}
async function openPath(path) {
    const st = JSON.parse(await invoke('wallet_open', { path }));
    S.openPath = st.path || '';
    await loadWallets();
    if (!st.ok)
        return toast(walletErr(st));
    if (st.file !== true) {
        toast(t('ERR_NO_FILE'));
        return showList();
    }
    showPassword();
}
function showFile() {
    lockBox(`<div style="font-weight:500;margin-bottom:10px">${t('OPEN_WALLET_FILE')}</div>
   <input class="inp" id="path" placeholder="${t('PATH_PLACEHOLDER')}" value="${esc(S.info.dir)}/">
   <div class="err" id="err"></div><button class="btn" style="width:100%" id="go">${t('OPEN')}</button>
   <div style="margin-top:12px"><span class="lk" id="back">${t('BACK')}</span></div>`);
    $('go').onclick = () => openPath($('path').value.trim());
    $('back').onclick = showList;
}
function fileName(name) {
    const base = name.trim().toLowerCase().replace(/[^a-zа-яё0-9_-]+/gi, '-').replace(/^-+|-+$/g, '');
    return `${base || 'wallet-' + Date.now().toString(36)}.nxcw`;
}
function newWalletForm(title, extra, button, onGo, back = showList) {
    lockBox(`<div style="font-weight:500;margin-bottom:12px">${title}</div>${extra}
   <input class="inp" id="name" placeholder="${t('NAME_PLACEHOLDER')}"><div style="height:8px"></div>
   <input class="inp" id="p1" type="password" placeholder="${t('PASSWORD_MIN8')}"><div style="height:8px"></div>
   <input class="inp" id="p2" type="password" placeholder="${t('PASSWORD_AGAIN')}">
   <label class="chk"><input type="checkbox" id="two"> ${t('TWO_PASSWORDS')}</label>
   <div id="twobox" style="display:none"><div class="mu sm" style="margin-bottom:6px">${t('TWO_PASSWORDS_HINT')}</div>
    <input class="inp" id="q1" type="password" placeholder="${t('SECOND_PASSWORD')}"><div style="height:8px"></div>
    <input class="inp" id="q2" type="password" placeholder="${t('SECOND_PASSWORD_AGAIN')}"></div>
   <div class="mu sm" style="margin-top:10px">${WEB ? t('WEB_FILE_NEXT') : t('FILE_SAVED_TO', esc(S.info.dir))}</div>
   <div class="err" id="err"></div>
   <button class="btn" style="width:100%" id="go">${button}</button>
   <div style="margin-top:12px"><span class="lk" id="back">${t('BACK')}</span></div>`);
    $('back').onclick = back;
    $('two').onchange = () => { $('twobox').style.display = $('two').checked ? '' : 'none'; };
    $('go').onclick = () => {
        const name = $('name').value.trim(), p1 = $('p1').value, p2 = $('p2').value;
        if ([...p1].length < 8) {
            $('err').textContent = t('ERR_WEAK_PASSWORD');
            return shake($('box'));
        }
        if (p1 !== p2) {
            $('err').textContent = t('ERR_PASSWORDS_DIFFER');
            return shake($('box'));
        }
        secondPass = '';
        if ($('two').checked) {
            const q1 = $('q1').value, q2 = $('q2').value;
            if ([...q1].length < 8) {
                $('err').textContent = t('ERR_WEAK_PASSWORD');
                return shake($('box'));
            }
            if (q1 !== q2) {
                $('err').textContent = t('ERR_PASSWORDS_DIFFER');
                return shake($('box'));
            }
            if (q1 === p1) {
                $('err').textContent = t('ERR_SAME_PASSWORDS');
                return shake($('box'));
            }
            secondPass = q1;
        }
        onGo(name, p1);
    };
}
/** Второй пароль из формы (пусто — один пароль). Уходит кошельку командой `password2` перед созданием. */
let secondPass = '';
async function sendSecond() {
    if (!secondPass)
        return true;
    const r = await call('wallet', `password2 ${secondPass}`);
    secondPass = '';
    if (!r.ok) {
        $('err').textContent = walletErr(r);
        return false;
    }
    return true;
}
async function prepareFile(name) {
    const st = JSON.parse(await invoke('wallet_open', { path: fileName(name) }));
    S.openPath = st.path || '';
    if (!st.ok) {
        $('err').textContent = walletErr(st);
        return false;
    }
    if (st.file === true) {
        $('err').textContent = t('ERR_NAME_TAKEN');
        shake($('box'));
        return false;
    }
    return true;
}
/** `gift` — из открытого тестового кошелька создаётся основной для подарка (J-156): свои слова, пароль и файл. */
function showCreate(gift = false) {
    const choose = `<div class="tabs seg" id="wcount"><span class="on" data-n="12">${t('WORDS_12')}</span><span data-n="24">${t('WORDS_24')}</span></div>
    <div class="mu sm" style="margin:6px 0 10px">${t('WORDS_COUNT_HINT')}</div>`;
    newWalletForm(t(gift ? 'GIFT_CREATE' : 'NEW_WALLET'), (gift ? `<div class="mu sm" style="margin-bottom:10px">${t(gift === 'raffle' ? 'RF_NEED_MAIN' : 'GIFT_CREATE_TEXT')}</div>` : '') + choose, t('CREATE'), async (name, pass) => {
        $('go').disabled = true;
        if (!gift && !await prepareFile(name) || !await sendSecond()) {
            $('go').disabled = false;
            return;
        }
        const n24 = document.querySelector('#wcount .on')?.getAttribute('data-n') === '24';
        const r = await call('wallet', gift ? `gift_new ${n24 ? 24 : 12} ${pass}` : `${n24 ? 'create24' : 'create'} ${pass}`);
        if (!r.ok) {
            $('err').textContent = walletErr(r);
            $('go').disabled = false;
            return;
        }
        showWords(String(r.words).split(' '), () => gift ? giftSaved(r, name, gift === 'raffle') : entered(r.address, true, name));
    }, gift ? unlockScreen : showList);
    document.querySelectorAll('#wcount span').forEach(el => el.onclick = () => document.querySelectorAll('#wcount span').forEach(x => x.classList.toggle('on', x === el)));
}
function showWords(words, done) {
    lockBox(`<div style="font-weight:500"><span class="ac">⚠</span> ${t('WRITE_WORDS', words.length)}</div>
   <div class="mu sm" style="margin-top:4px">${t('WORDS_WARNING')}</div>
   <div class="words">${words.map((w, i) => `<div><b>${i + 1}</b>${esc(w)}</div>`).join('')}</div>
   <button class="btn" style="width:100%" id="go">${t('WORDS_DONE')}</button>`);
    $('box').style.width = '380px';
    $('go').onclick = () => {
        const k = Math.floor(Math.random() * words.length);
        lockBox(`<div style="font-weight:500;margin-bottom:6px">${t('CHECK')}</div>
     <div class="mu sm" style="margin-bottom:10px">${t('ENTER_WORD_N', k + 1)}</div>
     <input class="inp" id="w" placeholder="${t('WORD_N', k + 1)}"><div class="err" id="err"></div>
     <button class="btn" style="width:100%" id="go">${t('VERIFY')}</button>
     <div style="margin-top:12px"><span class="lk" id="back">${t('SHOW_WORDS_AGAIN')}</span></div>`);
        const chk = () => {
            if ($('w').value.trim().toLowerCase() !== words[k]) {
                $('err').textContent = t('ERR_WORD_MISMATCH');
                return shake($('box'));
            }
            words.fill('');
            done();
        };
        $('go').onclick = chk;
        $('w').onkeydown = e => { if (e.key === 'Enter')
            chk(); };
        $('w').focus();
        $('back').onclick = () => showWords(words, done);
    };
}
function showRestore() {
    newWalletForm(t('RESTORE_WORDS'), `<textarea class="inp" id="words" rows="3" placeholder="${t('WORDS_PLACEHOLDER')}"></textarea><div style="height:8px"></div>`, t('RESTORE'), async (name, pass) => {
        const words = $('words').value.trim().toLowerCase().split(/\s+/);
        if (words.length !== 12 && words.length !== 24) {
            $('err').textContent = t('ERR_NEED_12');
            return shake($('box'));
        }
        $('go').disabled = true;
        if (!await prepareFile(name) || !await sendSecond()) {
            $('go').disabled = false;
            return;
        }
        const r = await call('wallet', `restore ${words.join(' ')} ${pass}`);
        if (!r.ok) {
            $('err').textContent = walletErr(r);
            $('go').disabled = false;
            return;
        }
        entered(r.address, true, name);
    });
}
/** Убрать экран входа: под ним уже открытый кошелёк. */
function unlockScreen() { document.body.classList.remove('locked'); $('lock').innerHTML = ''; }
/** Вошли: запомнить кошелёк, добавить в список (если новый), убрать размытие. */
async function entered(address, fresh, name = '') {
    vaults = [];
    vaultSig = '';
    vaultAt = 0;
    S.address = address.toUpperCase();
    S.recent = [];
    await invoke('wallet_remember');
    await loadWallets();
    if (!current()) {
        await call('wallet', `wallet_add ${name}`);
        await loadWallets();
    }
    S.name = current()?.name || name || t('WALLET_DEFAULT_NAME');
    if (WEB && fresh)
        await webSaveStep();
    unlockScreen();
    renderWho();
    go(WEB && !fresh && routed() || 'wallet');
    poll();
    nodeAutostart();
    call('node', `watch ${S.address}`);
    if (fresh)
        toast(t('WALLET_SAVED'));
}
// ---------- сайт: файл кошелька и предупреждения (J-140) ----------
/** На iPhone сайт с экрана «Домой» хранит данные отдельно от Safari — добавлять его надо до создания кошелька. */
function webIntro() {
    const ios = /iPhone|iPad/.test(navigator.userAgent) || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
    const home = navigator.standalone === true || matchMedia('(display-mode: standalone)').matches;
    return `<div class="weblogo"><img src="logo.png" alt=""><b>Cynix</b></div>${ios && !home ? `<div class="khint">${ic('info', 16)}<span>${t('WEB_IOS_HOME')}</span></div>` : ''}`;
}
const webFile = () => current()?.path || S.openPath;
/** Отметка «файл скачан»: у кошельков разных сетей имена могут совпасть. */
const savedKey = (WEB?.own ?? '') + 'saved:';
const webSaved = () => localStorage.getItem(savedKey + webFile()) === '1';
/** Отдать файл человеку: где браузер умеет — он сам выбирает папку. `started` — ушёл в загрузки, итог странице не виден. */
async function webDownload(main = '') {
    const file = main || webFile(), blob = await invoke('file_get', { path: file, main: !!main }), w = window;
    if (w.showSaveFilePicker) {
        try {
            const h = await w.showSaveFilePicker({ suggestedName: file }), out = await h.createWritable();
            await out.write(blob);
            await out.close();
            return 'saved';
        }
        catch (e) {
            if (e.name === 'AbortError')
                return 'cancelled';
        }
    }
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = file;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 60000);
    return 'started';
}
/** Обязательный шаг после создания: без файла или слов очистка браузера стирает кошелёк. */
function webSaveStep(main = '') {
    return new Promise(done => {
        lockBox(`<div style="font-weight:500">${ic('shield', 18)} ${t('WEB_SAVE_TITLE')}</div>
     <div class="mu sm" style="margin:8px 0">${t('WEB_SAVE_TEXT')}</div>
     <div class="khint">${ic('info', 16)}<span>${t('WEB_CACHE_WARN')}</span></div>
     <button class="btn" style="width:100%;margin-top:8px" id="dl">${t('WEB_SAVE_FILE')}</button>
     <button class="gh" style="width:100%;margin-top:8px;justify-content:center" id="go" disabled>${t('WEB_SAVED_YES')}</button>`);
        const ok = () => { localStorage.setItem(main ? 'main:saved:' + main : savedKey + webFile(), '1'); navigator.storage?.persist?.().catch(() => { }); done(); };
        $('dl').onclick = async () => { const r = await webDownload(main); if (r === 'saved')
            ok();
        else if (r === 'started')
            $('go').disabled = false; };
        $('go').onclick = ok;
    });
}
function webPickFile() {
    const i = document.createElement('input');
    i.type = 'file';
    i.onchange = async () => {
        const f = i.files?.[0];
        if (!f)
            return;
        const r = await invoke('file_put', { name: fileName(f.name.replace(/\.nxcw$/i, '')), data: await f.arrayBuffer() });
        if (!r.ok)
            return toast(t('WEB_BAD_FILE'));
        localStorage.setItem(savedKey + r.path, '1');
        navigator.storage?.persist?.().catch(() => { });
        openPath(r.path);
    };
    i.click();
}
async function logout() {
    await call('wallet', 'lock');
    S.balance = {};
    S.address = '';
    $('pop').innerHTML = '';
    await loadWallets();
    showPassword();
}
// ---------- значки (SVG, без внешних шрифтов) ----------
const I = {
    up: '<path d="M12 19V5M5 12l7-7 7 7"/>', down: '<path d="M12 5v14M19 12l-7 7-7-7"/>',
    qr: '<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><path d="M14 14h3v3h-3zM20 14v.01M14 20h.01M17 20h4v-3"/>',
    camera: '<path d="M4 8h3l2-3h6l2 3h3a1 1 0 011 1v10a1 1 0 01-1 1H4a1 1 0 01-1-1V9a1 1 0 011-1z"/><circle cx="12" cy="13" r="3.5"/>',
    image: '<rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="9" cy="10" r="2"/><path d="M21 16l-5-5-9 9"/>',
    copy: '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V5a2 2 0 012-2h10"/>',
    mine: '<path d="M3 21l8.5-8.5M14 3.5c2.6.2 4.8 1.6 6 3.8-2.2-1-4.6-1.1-6.8-.3M12.5 5.5l3.2 3.2"/><circle cx="17.5" cy="17.5" r="3.5"/><path d="M17.5 16v3"/>',
    net: '<circle cx="12" cy="5" r="2.2"/><circle cx="5" cy="18" r="2.2"/><circle cx="19" cy="18" r="2.2"/><circle cx="12" cy="12.5" r="1.6"/><path d="M12 7.2v3.7M10.7 13.5l-4 3M13.3 13.5l4 3"/>',
    lock: '<rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 018 0v3"/>',
    clock: '<path d="M3.5 12a8.5 8.5 0 102.5-6L3.5 8.5"/><path d="M3.5 4v4.5H8M12 7.5V12l3 2"/>',
    chev: '<path d="M6 9l6 6 6-6"/>',
    tick: '<path d="M5 12.5l4.5 4.5L19 7.5"/>', globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.6 3.8 5.6 3.8 9s-1.3 6.4-3.8 9c-2.5-2.6-3.8-5.6-3.8-9S9.5 5.6 12 3z"/>',
    ne: '<path d="M7 17L17 7M8 7h9v9"/>', sw: '<path d="M17 7L7 17M16 17H7V8"/>',
    pick: '<path d="M14 4l6 6M4 20l9-9M13 3c3 0 6 1 8 3-2-1-5-1-7 1"/>', store: '<path d="M4 9l1-5h14l1 5M4 9v11h16V9M4 9h16M9 20v-6h6v6"/>',
    shield: '<path d="M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6z"/>', wallet: '<rect x="3" y="6" width="18" height="14" rx="2"/><path d="M3 10h18M16 15h2"/>',
    list: '<path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/>', info: '<circle cx="12" cy="12" r="9"/><path d="M12 8h.01M11 12h1v5h1"/>',
    gear: '<circle cx="12" cy="12" r="3"/><path d="M19 12a7 7 0 00-.1-1.2l2-1.6-2-3.4-2.4 1a7 7 0 00-2-1.2L14 3h-4l-.5 2.6a7 7 0 00-2 1.2l-2.4-1-2 3.4 2 1.6a7 7 0 000 2.4l-2 1.6 2 3.4 2.4-1a7 7 0 002 1.2L10 21h4l.5-2.6a7 7 0 002-1.2l2.4 1 2-3.4-2-1.6c.1-.4.1-.8.1-1.2z"/>',
    power: '<path d="M12 3v8"/><path d="M6.3 6.8a8 8 0 1011.4 0"/>',
    minus: '<path d="M6 12h12"/>',
    mini: '<rect x="3" y="4" width="18" height="14" rx="2"/><rect x="12" y="11" width="7" height="5" rx="1" fill="currentColor"/>',
    expand: '<path d="M14 4h6v6M10 20H4v-6M20 4l-7 7M4 20l7-7"/>',
    eye: '<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
    eyeoff: '<path d="M3 3l18 18M10.6 5.1A9.8 9.8 0 0112 5c6.5 0 10 7 10 7a17 17 0 01-3.2 4.2M6.6 6.6C3.8 8.4 2 12 2 12s3.5 7 10 7c1.8 0 3.4-.5 4.8-1.3M9.9 9.9a3 3 0 004.2 4.2"/>',
    bolt: '<path d="M13 3L5 13h6l-1 8 8-10h-6z"/>', swap: '<path d="M7 7h12l-3-3M17 17H5l3 3"/>', x: '<path d="M6 6l12 12M18 6L6 18"/>',
    pen: '<path d="M4 20h4L19 9l-4-4L4 16zM14 6l4 4"/>', plus: '<path d="M12 5v14M5 12h14"/>', out: '<path d="M15 4h4v16h-4M10 8l-4 4 4 4M6 12h10"/>',
};
const ic = (n, s = 18) => `<svg class="ic" width="${s}" height="${s}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${I[n] || ''}</svg>`;
// ---------- модальное окно ----------
function modal(html, wide = false) { $('modal').innerHTML = `<div class="mback" id="mback"><div class="box${wide ? ' wide' : ''}" id="mbox">${html}</div></div>`; $('mback').onclick = e => { if (e.target === $('mback'))
    closeModal(); }; }
function closeModal() { stopCamera(); $('modal').innerHTML = ''; }
// ---------- левое меню ----------
function renderWho() {
    $('who').innerHTML = `<div class="wr" id="me">${avatar(S.name, S.address, 36)}<div style="min-width:0"><div class="name">${esc(S.name)}</div><div class="mu" style="font-size:11px">${esc(short(S.address))}</div></div><span class="mu" style="margin-left:auto">▾</span></div>
   <div class="mini" id="mini"><div class="sm" style="opacity:.8">${t('BALANCE')}</div><div class="mini-v"><span class="bnum" id="mininum">…</span> <small>NXC</small></div></div>`;
    $('me').onclick = togglePop;
    $('mini').onclick = () => go('wallet');
    renderMini();
}
/** Числа баланса: слева в карточке и крупно на экране кошелька — прокруткой изменившихся цифр. */
function renderMini() {
    if (!S.balance.ok)
        return;
    const m = document.getElementById('mininum');
    if (m)
        roll(m, nice(S.balance.balance_nxc));
    const b = document.getElementById('balnum');
    if (b)
        roll(b, nice(S.balance.balance_nxc));
}
function togglePop() {
    if ($('pop').innerHTML) {
        $('pop').innerHTML = '';
        return;
    }
    $('pop').innerHTML = `<div class="pop">${S.wallets.map((w, i) => `<div class="wr" data-i="${i}">${avatar(w.name, w.address, 30)}<div style="min-width:0"><div>${esc(w.name || t('NO_NAME'))}</div><div class="mu" style="font-size:11px">${esc(short(w.address))}</div></div>${isCurrent(w) ? `<span class="ac" style="margin-left:auto">✓</span>` : ''}</div>`).join('')}${otherRows()}
   <div class="poprow"><button class="gh" id="add">${ic('plus', 15)}${t('ADD')}</button><button class="gh" id="edit">${ic('pen', 15)}${t('EDIT')}</button><button class="gh" id="out" title="${t('LOG_OUT')}">${ic('out', 15)}</button></div></div>`;
    document.querySelectorAll('.pop .wr[data-i]').forEach(el => el.onclick = async () => {
        const w = S.wallets[Number(el.dataset.i)];
        $('pop').innerHTML = '';
        if (isCurrent(w))
            return;
        await call('wallet', 'lock');
        S.balance = {};
        S.address = '';
        openPath(w.path);
    });
    bindOthers();
    $('add').onclick = async () => { await call('wallet', 'lock'); S.address = ''; $('pop').innerHTML = ''; showList(); };
    $('edit').onclick = () => { $('pop').innerHTML = ''; editWallet(); };
    $('out').onclick = logout;
}
/** Имя и картинка кошелька. Имя хранит программа кошелька (`wallet_rename`), картинку — окно (только у себя). */
function editWallet() {
    const w = current();
    if (!w)
        return toast(t('WALLET_NOT_IN_LIST'));
    let pic = localStorage.getItem('avatar:' + w.address) || '';
    const draw = () => { $('epic').innerHTML = pic ? `<img src="${pic}">` : avatar($('ename')?.value || w.name, w.address, 88); };
    modal(`<div class="h" style="margin-bottom:14px">${t('WALLET_DEFAULT_NAME')}</div>
   <div style="display:flex;flex-direction:column;align-items:center;gap:8px">
    <label class="epic" id="epic" title="${t('CHOOSE_PICTURE')}"></label><input type="file" id="efile" accept="image/*" hidden>
    <div style="display:flex;gap:6px"><button class="gh" id="echoose">${ic('image', 15)}${t('PICTURE')}</button>${pic ? `<button class="gh" id="eclear">${t('REMOVE')}</button>` : ''}</div></div>
   <div class="lbl">${t('NAME')}</div><input class="inp" id="ename" value="${esc(w.name)}" maxlength="40">
   <div style="display:flex;gap:8px;justify-content:flex-end;margin-top:16px"><button class="gh" id="ecancel">${t('CANCEL')}</button><button class="btn" id="esave">${t('SAVE')}</button></div>
   <div style="border-top:1px solid var(--line);margin:14px 0 10px"></div><span class="lk bad" id="edel">${t('WALLET_DELETE')}</span>`);
    $('edel').onclick = askDelete;
    draw();
    const choose = () => $('efile').click();
    $('epic').onclick = choose;
    $('echoose').onclick = choose;
    const clear = document.getElementById('eclear');
    if (clear)
        clear.onclick = () => { pic = ''; draw(); };
    $('ename').oninput = draw;
    $('efile').onchange = async (e) => {
        const f = e.target.files?.[0];
        if (!f)
            return;
        pic = await squareImage(f, 160);
        draw();
    };
    $('ecancel').onclick = closeModal;
    $('esave').onclick = async () => {
        const name = $('ename').value.trim();
        if (name && name !== w.name) {
            const r = await call('wallet', `wallet_rename ${w.n} ${name}`);
            if (!r.ok)
                return toast(walletErr(r));
        }
        if (pic)
            localStorage.setItem('avatar:' + w.address, pic);
        else
            localStorage.removeItem('avatar:' + w.address);
        await loadWallets();
        S.name = current()?.name || name;
        renderWho();
        closeModal();
        go(S.page);
        toast(t('SAVED'));
    };
}
/** Удалить можно только кошелёк без операций в сети и не записанный на подарок (J-156). */
function askDelete() {
    const address = S.address, file = webFile();
    modal(`<div class="h" style="margin-bottom:10px">${t('WALLET_DELETE_ASK', esc(S.name))}</div><div class="mu">${t('WALLET_DELETE_HINT')}</div><div class="err" id="delerr"></div>
   <div style="display:flex;gap:8px;justify-content:flex-end;margin-top:14px"><button class="gh" id="delno">${t('CANCEL')}</button><button class="btn" id="delyes">${t('WALLET_DELETE')}</button></div>`);
    $('delno').onclick = closeModal;
    $('delyes').onclick = async () => {
        const b = $('delyes'), fail = (text) => { b.disabled = false; $('delerr').textContent = text; };
        if (S.sending)
            return toast(t('WAIT_TRANSFER'));
        // Узел, который догоняет сеть, может ещё не знать об операциях.
        if (S.node.syncing === true || S.node.syncing === 'true')
            return fail(t('BAR_SYNCING'));
        b.disabled = true;
        if (WEB?.nets.testnet !== undefined) {
            const g = await fetch(giftUrl('/' + address)).then(x => x.json()).catch(() => null);
            // Шлюз без акции отвечает «не найдено» — это не помеха, а вот без связи не знаем.
            if (!g)
                return fail(t('ERR_NODE_OFFLINE'));
            if (g.main)
                return fail(t('ERR_WALLET_GIFT'));
        }
        const r = await call('wallet', 'wallet_delete');
        if (!r.ok)
            return fail(walletErr(r));
        localStorage.removeItem('avatar:' + address);
        localStorage.removeItem(savedKey + file);
        S.balance = {};
        S.address = '';
        closeModal();
        await loadWallets();
        showList();
        toast(t('WALLET_DELETED'));
    };
}
/** Картинка → квадрат `size`×`size` (обрезка по центру), чтобы хранить маленькой. */
function squareImage(f, size) {
    return new Promise((ok, fail) => {
        const img = new Image();
        img.onerror = () => fail(new Error('not an image'));
        img.onload = () => {
            const c = document.createElement('canvas');
            c.width = c.height = size;
            const s = Math.min(img.width, img.height);
            c.getContext('2d').drawImage(img, (img.width - s) / 2, (img.height - s) / 2, s, s, 0, 0, size, size);
            URL.revokeObjectURL(img.src);
            ok(c.toDataURL('image/jpeg', 0.85));
        };
        img.src = URL.createObjectURL(f);
    });
}
const NAV = [['wallet', 'wallet', 'NAV_WALLET'], ['history', 'clock', 'NAV_HISTORY'], ['vault', 'shield', 'NAV_VAULT'],
    ['earn', '', 'NAV_EARN'], ['mining', 'mine', 'NAV_MINING', true], ['node', 'net', 'NAV_NODE', true], ['market', 'store', 'NAV_MARKET'], ['', '', ''], ['info', 'info', 'NAV_INFO'], ['settings', 'gear', 'NAV_SETTINGS']];
const READY = new Set(['wallet', 'history', 'vault', 'receive', 'send', 'mining', 'node', 'info', 'settings']);
const WEB_PAGES = new Set(['wallet', 'history', 'vault', 'settings']);
const PARENT = { receive: 'wallet', send: 'wallet' };
function renderNav() {
    const on = PARENT[S.page] || S.page;
    $('nav').innerHTML = (WEB ? NAV.filter(n => WEB_PAGES.has(n[0])) : NAV).map(([p, icon, key, sub]) => {
        if (!p)
            return '<div class="grow"></div>';
        if (sub && (p === 'mining' || p === 'node') && !S.earn)
            return '';
        if (p === 'earn')
            return `<div class="sect" data-p="earn"><span>${t(key)}</span><span class="chev${S.earn ? ' open' : ''}">${ic('chev', 15)}</span></div>`;
        const cls = ['it', sub ? 'sub' : '', p === on ? 'on' : '', READY.has(p) ? '' : 'soon'].join(' ');
        return `<div class="${cls}" data-p="${p}">${icon ? ic(icon, 18) : ''}<span>${t(key)}</span>${p === 'vault' && toSign() ? `<b class="cnt">${toSign()}</b>` : ''}</div>`;
    }).join('');
    document.querySelectorAll('#nav .it, #nav .sect').forEach(el => el.onclick = () => {
        if (el.dataset.p === 'earn') {
            S.earn = !S.earn;
            renderNav();
        }
        else
            go(el.dataset.p);
    });
}
/** Экран из адреса страницы: `#/settings`. */
const routed = () => { const p = location.hash.replace(/^#\/?/, ''); return Object.hasOwn(PAGES, p) && (WEB_PAGES.has(p) || ['receive', 'send', 'raffle'].includes(p)) ? p : ''; };
/** «Назад», «Вперёд» или адрес, вписанный руками. */
function onRoute() {
    const p = routed();
    // Пока экран закрыт паролем или идёт перевод, уходить некуда: адрес возвращаем.
    if (document.body.classList.contains('locked') || S.sending || !p) {
        if (S.page && S.address)
            history.pushState(null, '', '#/' + S.page);
        return;
    }
    if (p !== S.page) {
        closeModal();
        go(p);
    }
}
function go(p) {
    if (S.sending)
        return toast(t('WAIT_TRANSFER'));
    // На сайте у каждого экрана свой адрес, чтобы «Назад» вело на прежний экран, а не прочь с сайта (J-159).
    if (WEB && routed() !== p)
        history[routed() ? 'pushState' : 'replaceState'](null, '', '#/' + p);
    stopCamera();
    S.page = p;
    renderNav();
    const page = $('page');
    page.style.animation = 'none';
    void page.offsetWidth;
    page.style.animation = '';
    (PAGES[p] || soon)();
}
// ---------- экраны ----------
const PAGES = { node: pageNode, mining: pageMining, wallet: pageWallet, history: pageHistory, vault: pageVault, receive: pageReceive, send: pageSend, info: pageInfo, settings: pageSettings, raffle: pageRaffle };
function soon() { $('page').innerHTML = `<div class="card"><div class="h">${t('SOON')}</div><div class="mu" style="margin-top:6px">${t('SOON_TEXT')}</div></div>`; }
/** «10000.00000000» → «10000.00»: лишние нули в конце строки не показываем (сама сумма не меняется). */
/** Сумма как её дал кошелёк — все 8 знаков после точки (J-094). */
function nice(s) { return String(s ?? ''); }
/** Сумма с бледной дробной частью. */
function amt(s) { const [i, f] = nice(s).split('.'); return `${esc(i)}${f ? `<span class="frac">.${esc(f)}</span>` : ''}`; }
const nonzero = (v) => v !== undefined && v !== 0 && v !== '0' && v !== '';
function heroAmount() {
    const b = S.balance;
    if (b.error === 'not_launched')
        return `<div class="big">0 <span class="cur">NXC</span></div><div class="hsub">${t('BAR_NOT_LAUNCHED')}</div>`;
    if (!b.ok)
        return `<div class="big">${b.error === 'node_offline' ? `<span style="font-size:22px">${t('NO_NODE_LOWER')}</span>` : '…'}</div><div class="hsub">&nbsp;</div>`;
    return `<div class="big"><span class="bnum" id="balnum"></span> <span class="cur">NXC</span></div><div class="hsub">${heroSub()}</div>`;
}
function heroSub() {
    const b = S.balance;
    const extra = [nonzero(b.maturing) ? t('MATURING_AMOUNT', esc(nice(b.maturing_nxc))) : '', nonzero(b.locked) ? t('ON_MARKET_AMOUNT', esc(nice(b.locked_nxc))) : ''].filter(Boolean).join(' · ');
    return extra || '&nbsp;';
}
function pageWallet() {
    $('page').innerHTML = `${launchNote() ? `<div class="card ac">${launchNote()}</div>` : ''}${WEB && !webSaved() ? `<div class="khint" id="wsave" style="cursor:pointer">${ic('info', 16)}<span>${t('WEB_NOT_SAVED')}</span></div>` : ''}<div class="hero">
    <div class="hero-top">${avatar(S.name, S.address, 30)}<span>${esc(S.name)}</span><span class="tagw">${esc(netName())}</span></div>
    <div class="hlbl">${t('BALANCE')}</div><div id="bal">${heroAmount()}</div>
    <div class="acts"><button class="pill" id="s">${ic('ne', 18)}${t('SEND')}</button><button class="pill" id="r">${ic('sw', 18)}${t('RECEIVE')}</button></div>
   </div>
   ${WEB ? `<div id="gift">${giftCard()}</div><div id="rfcard">${raffleCard()}</div>` : ''}
   <div class="card"><div class="ctitle"><b>${t('RECENT')}</b><span class="link" id="all">${t('ALL_ARROW')}</span></div><div id="recent">${historyRows(S.recent.slice(0, 10), false) || emptyHistory()}</div></div>`;
    $('s').onclick = () => go('send');
    $('r').onclick = () => go('receive');
    $('all').onclick = () => go('history');
    const ws = document.getElementById('wsave');
    if (ws)
        ws.onclick = () => go('settings');
    if (WEB) {
        bindGift();
        bindRaffleCard();
        loadWebMine().then(loadGift);
        loadRaffle();
    }
    renderMini();
    loadRecent();
}
// ---------- история ----------
const KIND = {
    in: ['down', 'ok', 'K_IN'], out: ['up', 'tx', 'K_OUT'], self: ['swap', 'mu', 'K_SELF'], reward: ['pick', 'ac', 'K_REWARD'],
    node_register: ['shield', 'ac', 'K_NODE_REGISTER'], node_register_free: ['net', 'ac', 'K_NODE_REGISTER_FREE'], node_exit: ['shield', 'mu', 'K_NODE_EXIT'], node_proof: ['shield', 'mu', 'K_NODE_PROOF'],
    vault_create: ['shield', 'ac', 'K_VAULT_CREATE'], vault_add: ['plus', 'ok', 'K_VAULT_ADD'], vault_remove: ['minus', 'mu', 'K_VAULT_REMOVE'],
    lock_out: ['lock', 'ac', 'K_LOCK_OUT'], lock_in: ['lock', 'ac', 'K_LOCK_IN'], lock_claim: ['lock', 'ok', 'K_LOCK_CLAIM'], lock_taken: ['lock', 'mu', 'K_LOCK_TAKEN'],
    offer_open: ['store', 'ac', 'K_OFFER_OPEN'], offer_cancel: ['store', 'mu', 'K_OFFER_CANCEL'], offer_take: ['store', 'ac', 'K_OFFER_TAKE'], deal_done: ['store', 'ok', 'K_DEAL_DONE'],
};
const GROUP = { in: 'in', out: 'out', self: 'out', reward: 'reward', node_register: 'node', node_register_free: 'node', node_exit: 'node', node_proof: 'node', lock_out: 'market', lock_in: 'market', lock_claim: 'market', lock_taken: 'market', offer_open: 'market', offer_cancel: 'market', offer_take: 'market', deal_done: 'market' };
function dayName(ts) {
    if (!ts)
        return t('PENDING_GROUP');
    const d = new Date(ts * 1000), now = new Date(), y = new Date(now.getTime() - 86_400_000);
    if (d.toDateString() === now.toDateString())
        return t('TODAY');
    if (d.toDateString() === y.toDateString())
        return t('YESTERDAY');
    return d.toLocaleDateString(lang(), { day: 'numeric', month: 'long', year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric' });
}
function historyRows(list, days) {
    let last = '', out = '';
    for (const e of list) {
        const many = e.kind === 'reward' && Number(e.count) > 1;
        const [icon, color, tkey] = KIND[e.kind] || ['list', 'mu', ''];
        const title0 = tkey ? t(tkey) : String(e.kind);
        const ripe = e.kind === 'reward' && e.matured === true;
        const title = ripe ? (many ? t('REWARDS_MATURED_N', e.count) : t('K_REWARD_MATURED')) : many ? t('REWARDS_N', e.count) : title0;
        if (days) {
            const d = dayName(Number(e.time));
            if (d !== last) {
                out += `<div class="day">${esc(d)}</div>`;
                last = d;
            }
        }
        const sign = e.kind === 'in' || e.kind === 'reward' ? '+' : e.kind === 'out' || e.kind === 'offer_open' || e.kind === 'lock_out' ? '−' : '';
        const time = e.pending ? t('WAITS_BLOCK') : new Date(Number(e.time) * 1000).toLocaleString(lang(), days ? { hour: '2-digit', minute: '2-digit' } : { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
        const sub = [e.peer ? t(['in', 'lock_in', 'lock_claim'].includes(e.kind) ? 'FROM_X' : 'TO_X', short(e.peer)) : ripe ? (many ? t('AVAILABLE_RANGE', e.from_height, e.height) : t('AVAILABLE_AT', e.height)) : many ? t('BLOCKS_RANGE', e.from_height, e.height) : t('BLOCK_N', e.height), time, nonzero(e.fee) ? t('FEE_X', nice(e.fee_nxc)) : ''].filter(Boolean).join(' · ');
        const tag = e.maturing ? `<div class="tagm">${t('TAG_MATURING')}</div>` : e.pending ? `<div class="tagm">${t('TAG_QUEUED')}</div>` : '';
        out += `<div class="hrow" title="${esc(e.tx)}"><div class="hic c-${color}">${ic(icon, 17)}</div><div class="hmid"><div>${esc(title)}</div><div class="mu sm">${esc(sub)}</div></div>
      <div class="hamt"><div class="${sign === '+' ? (e.maturing ? 'mu' : 'ok') : ''}">${nonzero(e.amount) ? `${sign}${amt(e.amount_nxc)} <small>NXC</small>` : ''}</div>${tag}</div></div>`;
    }
    return out;
}
function emptyHistory() {
    return S.histErr ? `<div class="mu sm" style="padding:10px 0">${esc(S.histErr)}</div>` : `<div class="mu sm" style="padding:10px 0">${t('NO_HISTORY')}</div>`;
}
async function loadRecent() {
    const r = await call('wallet', 'history 0 100');
    if (r.ok) {
        S.recent = r.items || [];
        S.histErr = '';
        S.histHeight = r.height;
    }
    else
        S.histErr = r.error === 'not_launched' ? '' : r.error === 'node_old' ? t('NODE_OLD') : walletErr(r);
    const el = document.getElementById('recent');
    if (el)
        el.innerHTML = historyRows(S.recent.slice(0, 10), false) || emptyHistory();
}
let hist = [], histNext = 0, histFilter = 'all', histLoading = false;
function pageHistory() {
    hist = [];
    histNext = 0;
    const F = [['all', 'F_ALL'], ['in', 'F_IN'], ['out', 'F_OUT'], ['reward', 'F_REWARD'], ['market', 'F_MARKET'], ['node', 'F_NODE']];
    $('page').innerHTML = `<div class="card"><div class="ctitle"><div class="h">${ic('list')}${t('NAV_HISTORY')}</div></div>
   <div class="chips">${F.map(([f, key]) => `<span class="chip${f === histFilter ? ' on' : ''}" data-f="${f}">${t(key)}</span>`).join('')}</div>
   <div id="hl"></div><div id="hmore" style="text-align:center;margin-top:8px"></div></div>`;
    document.querySelectorAll('.chip').forEach(c => c.onclick = () => { histFilter = c.dataset.f; document.querySelectorAll('.chip').forEach(x => x.classList.toggle('on', x === c)); drawHistory(); });
    $('page').onscroll = () => { const p = $('page'); if (S.page === 'history' && histNext && p.scrollTop + p.clientHeight > p.scrollHeight - 80)
        moreHistory(); };
    moreHistory();
}
function drawHistory() {
    const list = hist.filter(e => histFilter === 'all' || GROUP[e.kind] === histFilter);
    $('hl').innerHTML = historyRows(list, true) || (histLoading ? '' : emptyHistory());
    $('hmore').innerHTML = histLoading ? `<span class="mu sm">${t('LOADING')}</span>` : histNext ? `<button class="gh" id="more">${t('SHOW_MORE')}</button>` : '';
    const m = document.getElementById('more');
    if (m)
        m.onclick = moreHistory;
}
async function moreHistory() {
    if (histLoading)
        return;
    histLoading = true;
    drawHistory();
    const r = await call('wallet', `history ${histNext} 50`);
    histLoading = false;
    if (S.page !== 'history')
        return;
    if (r.ok) {
        hist = hist.concat(r.items || []);
        histNext = Number(r.next) || 0;
        S.histErr = '';
    }
    else {
        S.histErr = r.error === 'not_launched' ? '' : r.error === 'node_old' ? t('NODE_OLD') : walletErr(r);
        histNext = 0;
    }
    drawHistory();
}
// ---------- получить ----------
function qrSvg(text) {
    const q = window.qrcode(0, 'Q');
    q.addData(text, 'Alphanumeric');
    q.make();
    const n = q.getModuleCount();
    let d = '';
    for (let y = 0; y < n; y++)
        for (let x = 0; x < n; x++)
            if (q.isDark(y, x))
                d += `M${x} ${y}h1v1h-1z`;
    return `<svg viewBox="-2 -2 ${n + 4} ${n + 4}" shape-rendering="crispEdges"><rect x="-2" y="-2" width="${n + 4}" height="${n + 4}" fill="#fff"/><path d="${d}" fill="#111"/></svg>`;
}
function pageReceive() {
    const addr = S.address.toUpperCase();
    $('page').innerHTML = `<div class="card recv">
    <div class="h" style="justify-content:center">${t('RECEIVE_TITLE')}</div>
    <div class="mu sm" style="text-align:center;margin:4px 0 14px">${t('RECEIVE_HINT')}</div>
    <div class="qrbox">${qrSvg(addr)}<div class="qrlogo">${avatar(S.name, S.address, 40)}</div></div>
    <div class="mono addr">${esc(addr.slice(0, 6))}<span class="mu">${esc(addr.slice(6, -6))}</span>${esc(addr.slice(-6))}</div>
    <div style="display:flex;gap:8px;justify-content:center"><button class="btn" id="copy">${ic('copy', 16)}${t('COPY_ADDRESS')}</button></div>
   </div>${WEB ? webMineCard() : `
   <div class="ctitle" style="margin:6px 2px 0"><b>${t('OTHER_WAYS')}</b></div>
   <div class="ways">
    <div class="way" data-p="market"><div class="hic c-ac">${ic('store', 18)}</div><div><b>${t('WAY_MARKET')}</b><div class="mu sm">${t('WAY_MARKET_HINT')}</div></div></div>
    <div class="way" data-p="mining"><div class="hic c-ac">${ic('pick', 18)}</div><div><b>${t('WAY_MINING')}</b><div class="mu sm">${t('WAY_MINING_HINT')}</div></div></div>
    <div class="way" data-p="node"><div class="hic c-ac">${ic('shield', 18)}</div><div><b>${t('WAY_NODE')}</b><div class="mu sm">${t('WAY_NODE_HINT')}</div></div></div>
   </div>`}`;
    $('copy').onclick = async () => {
        try {
            await navigator.clipboard.writeText(addr);
            toast(t('ADDRESS_COPIED'));
        }
        catch {
            const r = document.createRange();
            r.selectNodeContents(document.querySelector('.addr'));
            getSelection()?.removeAllRanges();
            getSelection()?.addRange(r);
            toast(t('ADDRESS_SELECTED'));
        }
    };
    bindWebMine();
    document.querySelectorAll('.way[data-p]').forEach(w => w.onclick = () => go(w.dataset.p));
}
// ---------- QR: из фото и с камеры ----------
/** Адрес из текста QR: сам адрес или «cynix:АДРЕС…». */
function addressIn(text) { return (text.match(/M1[0-9A-Z]{20,}/i)?.[0] || '').toUpperCase(); }
function readQr(img, w, h) {
    const c = document.createElement('canvas');
    const k = Math.min(1, 1200 / Math.max(w, h));
    c.width = Math.round(w * k);
    c.height = Math.round(h * k);
    const g = c.getContext('2d', { willReadFrequently: true });
    g.drawImage(img, 0, 0, c.width, c.height);
    const d = g.getImageData(0, 0, c.width, c.height);
    return window.jsQR(d.data, d.width, d.height, { inversionAttempts: 'attemptBoth' })?.data || '';
}
function qrFromFile(f, done) {
    const img = new Image();
    img.onload = () => { const a = addressIn(readQr(img, img.width, img.height)); URL.revokeObjectURL(img.src); a ? done(a) : toast(t('QR_NOT_FOUND')); };
    img.onerror = () => toast(t('NOT_IMAGE'));
    img.src = URL.createObjectURL(f);
}
let stream = null, scanTimer = 0;
function stopCamera() { clearInterval(scanTimer); stream?.getTracks().forEach(t => t.stop()); stream = null; }
async function qrFromCamera(done) {
    modal(`<div class="ctitle"><div class="h">${ic('camera')}${t('CAMERA_AIM')}</div><span class="link" id="cx">${ic('x')}</span></div>
   <div class="cam"><video id="vid" playsinline muted></video><div class="frame"></div></div><div class="mu sm" id="cst" style="text-align:center;margin-top:8px">${t('CAMERA_STARTING')}</div>`, true);
    $('cx').onclick = closeModal;
    try {
        stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: 'environment' } });
    }
    catch (e) {
        $('cst').textContent = t('CAMERA_UNAVAILABLE', e.name === 'NotAllowedError' ? t('CAMERA_DENIED') : e.message || t('CAMERA_NOT_FOUND'));
        return;
    }
    const v = $('vid');
    v.srcObject = stream;
    await v.play().catch(() => { });
    $('cst').textContent = t('CAMERA_SEARCHING');
    scanTimer = window.setInterval(() => {
        if (!v.videoWidth)
            return;
        const a = addressIn(readQr(v, v.videoWidth, v.videoHeight));
        if (a) {
            closeModal();
            done(a);
        }
    }, 250);
}
// ---------- отправить ----------
let feeTimer = 0, lastFee = {};
function pageSend() {
    $('page').innerHTML = `<div class="card" id="form">
   <div class="ftitle"><span class="hball">${ic('up', 18)}</span>${t('SEND')}</div>
   <div class="lbl">${t('SEND_TO')}</div>
   <div style="display:flex;gap:6px"><input class="inp mono" id="to" placeholder="${t('ADDRESS_PLACEHOLDER')}">
    <button class="gh sq" id="qimg" title="${t('QR_FROM_IMAGE')}">${ic('image')}</button><button class="gh sq" id="qcam" title="${t('QR_FROM_CAMERA')}">${ic('camera')}</button></div>
   <input type="file" id="qfile" accept="image/*" hidden>
   <div class="lbl">${t('AMOUNT')}</div><div class="amtbox"><input class="inp" id="amt" placeholder="0.00"><span class="npill">NXC</span></div>
   <div class="mu sm" style="margin-top:4px">${t('ON_BALANCE', S.balance.ok ? esc(nice(S.balance.balance_nxc)) + ' NXC' : '…')}</div>
   <div id="fee" class="mu sm" style="margin-top:12px;min-height:40px"></div>
   <div style="margin-top:12px;display:flex;gap:8px;justify-content:flex-end"><button class="gh" id="cancel">${t('CANCEL')}</button><button class="btn" id="send" disabled>${t('SEND')}</button></div></div>`;
    const upd = () => { clearTimeout(feeTimer); $('send').disabled = true; feeTimer = window.setTimeout(checkFee, 400); };
    const put = (a) => { $('to').value = a; upd(); toast(t('QR_INSERTED')); $('amt').focus(); };
    $('to').oninput = upd;
    $('amt').oninput = upd;
    $('qimg').onclick = () => $('qfile').click();
    $('qfile').onchange = e => { const f = e.target.files?.[0]; if (f)
        qrFromFile(f, put); };
    $('qcam').onclick = () => qrFromCamera(put);
    // Картинку с QR можно просто перетащить в окно.
    $('form').ondragover = e => e.preventDefault();
    $('form').ondrop = e => { e.preventDefault(); const f = e.dataTransfer?.files?.[0]; if (f)
        qrFromFile(f, put); };
    $('cancel').onclick = () => go('wallet');
    $('send').onclick = doSend;
}
const sendTo = () => $('to').value.trim();
const sendAmt = () => $('amt').value.trim().replace(',', '.').replace(/\s/g, '');
async function checkFee() {
    const to = sendTo(), amt = sendAmt();
    if (!to || !amt) {
        $('fee').innerHTML = '';
        return;
    }
    const r = await call('wallet', `fee ${to} ${amt}`);
    if (to !== sendTo() || amt !== sendAmt())
        return;
    lastFee = r;
    if (!r.ok) {
        const m = { bad_address: 'ERR_BAD_ADDRESS', bad_amount: 'ERR_BAD_AMOUNT', not_enough_funds: 'ERR_NOT_ENOUGH', node_offline: 'ERR_NODE_OFFLINE' };
        $('fee').innerHTML = `<span class="bad">${esc(m[r.error] ? t(m[r.error]) : why(r))}</span>`;
        return;
    }
    const fast = r.fee_fast_nxc && r.fee_fast !== 0 && r.fee_fast !== '0';
    $('fee').innerHTML = `<div class="row"><span>${fast ? t('FAST_TRANSFER') : t('FEE')}</span><span style="color:var(--tx)">${esc(fast ? r.fee_fast_nxc : r.fee_nxc)} NXC</span></div>
    <div class="row"><span>${t('BALANCE_NOW')}</span><span style="color:var(--tx)">${esc(r.balance_nxc)} NXC</span></div>`;
    $('send').disabled = false;
    $('send').textContent = t('SEND_X', amt);
}
async function doSend() {
    const to = sendTo(), amt = sendAmt(), f = lastFee;
    const fast = f.fee_fast_nxc && f.fee_fast !== 0 && f.fee_fast !== '0';
    S.sending = true;
    $('page').innerHTML = `<div class="card"><div class="flow">
    <div class="ring"><div class="sand" id="sand">${Array.from({ length: 18 }, (_, i) => `<i style="left:${8 + (i * 37) % 110}px;animation-delay:${(i * 0.23) % 1.6}s"></i>`).join('')}</div>
     <svg width="150" height="150"><circle cx="75" cy="75" r="66" fill="none" stroke="var(--line)" stroke-width="8"/>
     <circle id="arc" cx="75" cy="75" r="66" fill="none" stroke="var(--ac)" stroke-width="8" stroke-linecap="round" stroke-dasharray="415" stroke-dashoffset="415" style="transition:stroke-dashoffset 1s linear"/></svg>
     <div class="num" id="num"><div style="font-size:34px;font-weight:600" id="sec">0</div><div class="mu" style="font-size:11px">${t('SECONDS')}</div></div></div>
    <div style="font-size:15px;font-weight:500;margin-top:12px" id="title">${t('SENDING')}</div>
    <div class="mu sm" style="margin-top:2px" id="sub">${esc(amt)} NXC → ${esc(short(to))}</div>
    <div class="steps"><div class="st done"><div class="d"></div>${t('ST_SIGNED')}</div><div class="st now" id="s1"><div class="d"></div>${fast ? t('ST_WAIT_MINERS') : t('ST_SENT')}</div>
     <div class="st" id="s2"><div class="d"></div>${fast ? t('ST_FIND_BLOCK') : t('ST_WAIT_BLOCK')}</div><div class="st" id="s3"><div class="d"></div>${t('ST_IN_CHAIN')}</div></div>
    <div style="margin-top:16px;display:none" id="done"><button class="btn" id="ok">${t('DONE')}</button></div></div></div>`;
    // Часы — только показ прошедшего времени; итог берётся из ответа кошелька.
    let s = 0;
    const total = 10;
    const tick = window.setInterval(() => {
        s++;
        const sec = document.getElementById('sec');
        if (sec)
            sec.textContent = String(s);
        $('arc').style.strokeDashoffset = String(415 - 415 * Math.min(s, total) / total);
        if (s === 5 && fast) {
            $('s1').className = 'st done';
            $('s2').className = 'st now';
            $('sub').textContent = t('NO_MINERS_LIGHT');
        }
    }, 1000);
    const r = fast ? await call('wallet', `send_fast ${to} ${amt}`) : await call('wallet', `send ${to} ${amt} ${String(f.fee_nxc).replace(/\s/g, '')}`);
    clearInterval(tick);
    S.sending = false;
    $('sand').style.display = 'none';
    $('done').style.display = '';
    const arc = $('arc');
    if (r.ok) {
        ['s1', 's2', 's3'].forEach(id => $(id).className = 'st done');
        arc.style.strokeDashoffset = '0';
        arc.style.stroke = 'var(--ok)';
        $('num').innerHTML = '<div class="check">✓</div>';
        if (fast) {
            $('title').textContent = t('DELIVERED_IN', r.seconds);
            $('sub').textContent = `${r.how === 'light' ? t('LIGHT_BY_YOU') : t('TAKEN_BY_MINER')} · ${t('FEE_X', r.fee_nxc)} NXC`;
        }
        else {
            $('title').textContent = t('SENT');
            $('sub').textContent = `${t('SENT_NEXT_BLOCK')} · ${t('FEE_X', r.fee_nxc)} NXC`;
        }
    }
    else {
        arc.style.stroke = 'var(--bad)';
        $('num').innerHTML = '<div class="check" style="color:var(--bad)">✕</div>';
        $('title').textContent = t('NOT_SENT');
        $('sub').textContent = walletErr(r);
    }
    $('ok').onclick = () => go('wallet');
    poll();
}
// ---------- сейф: счёт с несколькими подписями (SPEC 2.5, J-133) ----------
let vaults = [], vaultErr = '', vaultSig = '', vaultAt = 0;
const toSign = () => vaults.reduce((n, v) => n + (v.requests || []).filter((q) => !yes(q.signed_by_me) && !yes(q.ready)).length + openJoins(v).length, 0);
async function loadVaults() {
    const r = await call('wallet', 'multi_list');
    vaultAt = Date.now();
    const before = toSign();
    if (r.ok) {
        vaults = r.items || [];
        vaultErr = '';
    }
    else
        vaultErr = r.error === 'node_old' ? t('VAULT_NODE_OLD') : walletErr(r);
    const sig = JSON.stringify([vaults, vaultErr]);
    if (sig === vaultSig)
        return;
    vaultSig = sig;
    renderNav();
    if (toSign() > before)
        toast(t('VAULT_NEW_REQUEST'));
    if (S.page === 'vault')
        drawVaults();
}
function vaultName(v) { return String(v.name || '') || t(yes(v.saved) ? 'NAV_VAULT' : 'VAULT_FROM_OTHER'); }
/** Чей адрес: свой, известный кошелёк этого устройства или просто сокращённый адрес. */
function whose(a) {
    if (a === S.address.toUpperCase())
        return t('VAULT_ME');
    const w = S.wallets.find(w => String(w.address).toUpperCase() === a);
    return w?.name ? String(w.name) : short(a);
}
function pageVault() {
    $('page').innerHTML = `<div class="card"><div class="ctitle"><div class="h">${ic('shield')}${t('NAV_VAULT')}</div><div style="display:flex;gap:8px"><button class="gh" id="vjoin">${ic('plus', 15)}${t('VAULT_ADD')}</button><button class="btn" id="vnew">${ic('shield', 15)}${t('VAULT_CREATE')}</button></div></div>
   <div class="mu sm">${t('VAULT_ABOUT')}</div></div><div id="vlist" class="vlist"></div>`;
    $('vnew').onclick = vaultCreate;
    $('vjoin').onclick = vaultJoin;
    drawVaults();
    loadVaults();
}
function drawVaults() {
    const box = document.getElementById('vlist');
    if (!box)
        return;
    box.innerHTML = (vaultErr ? `<div class="card bad">${esc(vaultErr)}</div>` : '') + (vaults.length || vaultErr ? '' : `<div class="card mu">${t(vaultAt ? 'VAULT_EMPTY' : 'LOADING')}</div>`)
        + vaults.map((v, i) => {
            const signed = new Set();
            const reqs = (v.requests || []).map((q, k) => {
                (q.signers || []).forEach((a) => signed.add(a));
                const mine = yes(q.signed_by_me), ready = yes(q.ready);
                const days = Math.max(1, Math.ceil((Number(q.expires) - Date.now() / 1000) / 86400));
                return `<div class="vreq${!mine && !ready ? ' ask' : ''}"><div class="hic c-ac">${ic(q.act === 'add' ? 'plus' : q.act === 'remove' ? 'minus' : 'ne', 17)}</div><div class="hmid"><div>${q.act === 'add' ? `<b>${t('VAULT_LET_IN')}</b> ${esc(joinName(v, q.to))}` : q.act === 'remove' ? `<b>${t('VAULT_KICK')}</b> ${esc(whose(q.to))}` : `<b>${amt(q.amount_nxc)} NXC</b> → ${esc(whose(q.to))}`}</div>
        <div class="mu sm">${t('VAULT_SIGNED_N', q.signed, v.need)}: ${esc((q.signers || []).map(whose).join(', '))} · ${t('VAULT_DAYS', days)}</div></div>
        ${ready ? `<button class="gh" data-sign="${i}:${k}">${t('VAULT_RESEND')}</button>` : mine ? `<span class="mu sm">${t('VAULT_WAIT_OTHERS')}</span>` : `<button class="btn" data-sign="${i}:${k}">${t('VAULT_SIGN')}</button>`}</div>`;
            }).join('');
            const open = yes(v.open);
            if (yes(v.waiting))
                return `<div class="card"><div class="ctitle"><div class="h">${esc(vaultName(v))}<span class="badge">${t('VAULT_WAITING')}</span></div><span class="mono mu sm">${esc(short(v.address))}</span></div>
      <div class="mu sm">${t('VAULT_WAITING_HINT', vaultPeople(v), vaultRule(v))}</div></div>`;
            const asks = openJoins(v).map(j => {
                const k = v.joins.indexOf(j);
                return `<div class="vreq ask"><div class="hic c-ac">${ic('plus', 17)}</div><div class="hmid"><div><b>${esc(j.name || short(j.key))}</b> ${t('VAULT_ASKS')}</div><div class="mu sm mono">${esc(short(j.key))}</div></div>
      <button class="gh" data-no="${i}:${k}">${t('VAULT_DECLINE')}</button><button class="btn" data-in="${i}:${k}">${t('VAULT_LET_IN')}</button></div>`;
            }).join('');
            const shown = v.members.slice(0, 12), more = v.members.length - shown.length;
            return `<div class="card"><div class="ctitle"><div class="h">${esc(vaultName(v))}<span class="badge">${t('VAULT_M_OF_N', v.need, v.members.length)}</span></div><span class="mono mu sm">${esc(short(v.address))}</span></div>
     <div class="vbal">${amt(v.balance_nxc)} <small>NXC</small></div>
     ${open ? `<div class="mu sm">${t('VAULT_PEOPLE_NOW')}: ${esc(vaultPeople(v))} · ${t('VAULT_HOW_MANY').toLowerCase()}: ${esc(vaultRule(v))}</div>` : ''}
     <div class="vmem">${shown.map((a) => `<span class="chip" title="${esc(a)}"${open && v.members.length > 1 ? ` data-kick="${i}:${esc(a)}"` : ''}>${esc(whose(a))}</span>`).join('')}${more > 0 ? `<span class="chip">+${more}</span>` : ''}</div>
     ${asks ? `<div class="lbl">${t('VAULT_JOINS')}</div>${asks}` : ''}
     ${reqs ? `<div class="lbl">${t('VAULT_REQUESTS')}</div>${reqs}${v.requests.length > 1 ? `<div class="mu sm">${t('VAULT_ONE_PASSES')}</div>` : ''}` : ''}
     <div class="vact"><button class="btn" data-act="pay:${i}">${ic('ne', 15)}${t('SEND')}</button><button class="gh" data-act="in:${i}">${ic('sw', 15)}${t('VAULT_TOP_UP')}</button><button class="gh" data-act="hist:${i}">${ic('clock', 15)}${t('NAV_HISTORY')}</button>
      ${open ? `<button class="gh" data-act="invite:${i}">${ic('plus', 15)}${t('VAULT_INVITE')}</button>` : yes(v.saved) ? `<span class="link" style="margin-left:auto" data-act="del:${i}">${t('VAULT_REMOVE')}</span>` : `<button class="gh" style="margin-left:auto" data-act="keep:${i}">${t('VAULT_KEEP')}</button>`}</div></div>`;
        }).join('');
    box.querySelectorAll('[data-sign]').forEach(b => b.onclick = () => { const [i, k] = b.dataset.sign.split(':').map(Number); vaultSign(vaults[i], vaults[i].requests[k]); });
    box.querySelectorAll('[data-in]').forEach(b => b.onclick = () => { const [i, k] = b.dataset.in.split(':').map(Number); vaultAccept(vaults[i], vaults[i].joins[k]); });
    box.querySelectorAll('[data-no]').forEach(b => b.onclick = () => {
        const [i, k] = b.dataset.no.split(':').map(Number);
        localStorage.setItem('vault_hidden', JSON.stringify([...hiddenJoins(), joinId(vaults[i], vaults[i].joins[k])].slice(-200)));
        drawVaults();
        renderNav();
    });
    box.querySelectorAll('[data-kick]').forEach(b => b.onclick = () => { const [i, a] = b.dataset.kick.split(':'); vaultKick(vaults[Number(i)], a); });
    box.querySelectorAll('[data-act]').forEach(b => b.onclick = async () => {
        const [what, i] = b.dataset.act.split(':'), v = vaults[Number(i)];
        if (what === 'pay')
            vaultPay(v);
        else if (what === 'invite')
            vaultInvite(v);
        else if (what === 'in')
            vaultTopUp(v);
        else if (what === 'hist')
            vaultHistory(v);
        else if (what === 'keep') {
            await call('wallet', `multi_create ${v.need} ${v.members.join(',')} ${t('NAV_VAULT')}`);
            loadVaults();
        }
        else
            vaultRemove(v);
    });
}
const mhead = (title) => `<div class="ctitle"><div class="h">${title}</div><span class="link" id="cx">${ic('x')}</span></div>`;
/** Новый сейф: сколько людей и сколько подписей — на выбор; людей впускают потом, по адресу сейфа. */
function vaultCreate() {
    modal(`${mhead(t('VAULT_CREATE_TITLE'))}
   <div class="way" id="vopen" style="margin-bottom:10px"><div class="hic c-ac">${ic('plus', 18)}</div><div><b>${t('VAULT_KIND_OPEN')}</b><div class="mu sm">${t('VAULT_KIND_OPEN_HINT')}</div></div></div>
   <div class="way" id="vfixed"><div class="hic c-ac">${ic('shield', 18)}</div><div><b>${t('VAULT_KIND_FIXED')}</b><div class="mu sm">${t('VAULT_KIND_FIXED_HINT')}</div></div></div>`, true);
    $('cx').onclick = closeModal;
    $('vopen').onclick = vaultCreateOpen;
    $('vfixed').onclick = vaultCreateFixed;
}
/** Постоянный состав (SPEC 2.5): адреса и число подписей задаются сразу, в цепь ничего не пишется.
 *  Так делается сейф фонда — адрес можно получить и до запуска сети. */
function vaultCreateFixed() {
    modal(`${mhead(t('VAULT_KIND_FIXED'))}
   <div class="lbl">${t('VAULT_NAME')}</div><input class="inp" id="vn" maxlength="30" placeholder="${t('VAULT_NAME_HINT')}">
   <div class="lbl">${t('VAULT_ADDRESSES')}</div><textarea class="inp mono" id="vkeys" rows="5" spellcheck="false" style="resize:vertical">${esc(S.address.toUpperCase())}\n</textarea>
   <div class="lbl">${t('VAULT_HOW_MANY')}</div><input class="inp" id="vcount" type="number" min="1" max="7" value="2">
   <div class="khint" style="margin-top:10px">${ic('info', 16)}<span id="vex">${t('VAULT_FIXED_HINT')}</span></div>
   <div class="err" id="verr"></div><button class="btn" id="vgo" style="width:100%">${t('VAULT_CREATE')}</button>`, true);
    $('cx').onclick = closeModal;
    $('vgo').onclick = async () => {
        const keys = $('vkeys').value.split(/[\s,;]+/).filter(Boolean).join(',');
        const r = await call('wallet', `multi_create ${Number($('vcount').value) || 0} ${keys || '-'} ${$('vn').value.trim() || t('NAV_VAULT')}`);
        if (!r.ok) {
            $('verr').textContent = vaultWhy(r);
            return;
        }
        modal(`${mhead(t('VAULT_FIXED_DONE'))}<div class="mu sm" style="margin-bottom:10px">${t('VAULT_FIXED_CHECK')}</div><div class="mono addr">${esc(r.address)}</div><button class="btn" id="vcopy" style="width:100%">${ic('copy', 16)}${t('COPY_ADDRESS')}</button>`, true);
        $('cx').onclick = closeModal;
        $('vcopy').onclick = async () => { await navigator.clipboard.writeText(r.address).catch(() => { }); toast(t('ADDRESS_COPIED')); };
        loadVaults();
    };
}
function vaultCreateOpen() {
    let limited = false, share = false, part = '1/2';
    modal(`${mhead(t('VAULT_CREATE_TITLE'))}
   <div class="lbl">${t('VAULT_NAME')}</div><input class="inp" id="vn" maxlength="30" placeholder="${t('VAULT_NAME_HINT')}">
   <div class="lbl">${t('VAULT_PEOPLE')}</div><div class="tabs seg" id="vlim"></div><input class="inp" id="vmax" type="number" min="1" max="1000" value="5" style="margin-top:6px">
   <div class="lbl">${t('VAULT_HOW_MANY')}</div><div class="tabs seg" id="vkind"></div>
   <input class="inp" id="vcount" type="number" min="1" max="100" value="2" style="margin-top:6px">
   <div id="vparts"><div class="vmem">${['1/4', '1/3', '1/2', '2/3', '1/1'].map(p => `<span class="chip" data-part="${p}">${p === '1/1' ? t('VAULT_ALL') : p}</span>`).join('')}<input class="inp vown" id="vown" placeholder="${t('VAULT_OWN_PART')}"></div></div>
   <div class="khint" style="margin-top:10px">${ic('info', 16)}<span id="vex"></span></div>
   <div class="err" id="verr"></div><button class="btn" id="vgo" style="width:100%">${t('VAULT_CREATE')}</button>`, true);
    const val = (id) => $(id).value.trim();
    const rule = () => share ? val('vown') || part : val('vcount');
    const draw = () => {
        $('vlim').innerHTML = `<span class="${limited ? '' : 'on'}">${t('VAULT_UNLIMITED')}</span><span class="${limited ? 'on' : ''}">${t('VAULT_LIMITED')}</span>`;
        $('vkind').innerHTML = `<span class="${share ? '' : 'on'}">${t('VAULT_BY_COUNT')}</span><span class="${share ? 'on' : ''}">${t('VAULT_BY_SHARE')}</span>`;
        const [l0, l1] = Array.from($('vlim').children), [k0, k1] = Array.from($('vkind').children);
        l0.onclick = () => { limited = false; draw(); };
        l1.onclick = () => { limited = true; draw(); };
        k0.onclick = () => { share = false; draw(); };
        k1.onclick = () => { share = true; draw(); };
        $('vmax').style.display = limited ? '' : 'none';
        $('vcount').style.display = share ? 'none' : '';
        $('vparts').style.display = share ? '' : 'none';
        document.querySelectorAll('[data-part]').forEach(c => c.classList.toggle('on', !val('vown') && c.dataset.part === part));
        // Пример для людей: само правило считает сеть.
        const people = limited ? Math.max(1, Number(val('vmax')) || 1) : 10, [a, b] = rule().split('/').map(Number);
        const need = b ? Math.ceil(people * a / b) : Math.min(a, people);
        $('vex').textContent = t('VAULT_EXAMPLE', people, need > 0 ? need : '?');
    };
    draw();
    ['vmax', 'vcount', 'vown'].forEach(id => { $(id).oninput = draw; });
    document.querySelectorAll('[data-part]').forEach(c => c.onclick = () => { part = c.dataset.part; $('vown').value = ''; draw(); });
    $('cx').onclick = closeModal;
    $('vgo').onclick = async () => {
        const max = limited ? val('vmax') : '0';
        if (!/^\d+(\/\d+)?$/.test(rule()) || !/^\d+$/.test(max) || (limited && Number(max) < 1)) {
            $('verr').textContent = t('VAULT_BAD_RULE');
            return;
        }
        vaultRun(`vault_create ${rule()} ${max} ${val('vn') || t('NAV_VAULT')}`, 'vex', () => { closeModal(); toast(t('VAULT_CREATED')); });
    };
}
/** Команда, которая может ждать блока: кнопка гаснет, пояснение в `note` меняется, ошибка — под ним. */
async function vaultRun(cmd, note, done, waits = true) {
    $('vgo').disabled = true;
    $('verr').textContent = '';
    if (waits)
        $(note).textContent = t('VAULT_SENDING');
    S.sending = true;
    const r = await call('wallet', cmd).finally(() => { S.sending = false; });
    const err = document.getElementById('verr');
    if (r.ok)
        done(r);
    else if (err) {
        err.textContent = vaultWhy(r);
        $('vgo').disabled = false;
    }
    else
        toast(vaultWhy(r));
    loadVaults();
    poll();
}
/** Добавить чужой сейф: адрес → что это за сейф → заявка, которую одобряют участники. */
function vaultJoin() {
    modal(`${mhead(t('VAULT_JOIN_TITLE'))}<div class="lbl">${t('VAULT_ADDRESS')}</div><input class="inp mono" id="vaddr" placeholder="${t('ADDRESS_PLACEHOLDER')}">
   <div class="err" id="verr"></div><button class="btn" id="vgo" style="width:100%">${t('VAULT_PAY_NEXT')}</button>`, true);
    $('cx').onclick = closeModal;
    $('vgo').onclick = async () => {
        const a = $('vaddr').value.trim();
        if (!a || /\s/.test(a)) {
            $('verr').textContent = t('ERR_BAD_ADDRESS');
            return;
        }
        const r = await call('wallet', `vault_info ${a}`);
        if (!document.getElementById('verr'))
            return;
        if (!r.ok || yes(r.member)) {
            $('verr').textContent = vaultWhy(r.ok ? { error: 'already_member' } : r);
            return;
        }
        modal(`${mhead(t('VAULT_JOIN_TITLE'))}<div class="row"><span class="mu">${t('VAULT_NAME')}</span><b>${esc(r.name)}</b></div>
     <div class="row"><span class="mu">${t('VAULT_PEOPLE_NOW')}</span><span>${esc(vaultPeople(r))}</span></div><div class="row"><span class="mu">${t('VAULT_HOW_MANY')}</span><span>${esc(vaultRule(r))}</span></div>
     <div class="lbl">${t('VAULT_YOUR_NAME')}</div><input class="inp" id="vyou" maxlength="30" value="${esc(S.name)}">
     <div class="khint" style="margin-top:10px">${ic('info', 16)}<span id="vst">${t('VAULT_JOIN_HINT')}</span></div>
     <div class="err" id="verr"></div><button class="btn" id="vgo" style="width:100%">${t('VAULT_ASK_IN')}</button>`, true);
        $('cx').onclick = closeModal;
        $('vgo').onclick = () => vaultRun(`vault_join ${a} ${$('vyou').value.trim()}`, 'vst', () => { closeModal(); toast(t('VAULT_ASKED')); }, false);
    };
}
const vaultRule = (v) => String(v.rule) === '1/1' ? t('VAULT_ALL') : String(v.rule).includes('/') ? t('VAULT_RULE_SHARE', v.rule) : t('VAULT_RULE_COUNT', v.rule);
const vaultPeople = (v) => Number(v.max) ? t('VAULT_M_OF_N', v.people, v.max) : `${v.people} · ${t('VAULT_UNLIMITED').toLowerCase()}`;
/** Отклонённые заявки прячет только это окно: остальные участники решают сами. */
const joinId = (v, j) => `${v.address}:${j.key}:${j.time}`;
const hiddenJoins = () => { try {
    return JSON.parse(localStorage.getItem('vault_hidden') || '[]');
}
catch {
    return [];
} };
/** Заявки, на которые ещё никто не ответил: начатые одобрения показаны среди запросов на подпись. */
function openJoins(v) {
    if (yes(v.waiting))
        return [];
    const hidden = hiddenJoins();
    return (v.joins || []).filter((j) => !hidden.includes(joinId(v, j)) && !(v.requests || []).some((q) => q.act === 'add' && q.to === j.key));
}
function vaultAccept(v, j) {
    vaultConfirm(v, { act: 'add', to: j.key, name: j.name }, `vault_accept ${v.address} ${j.key}`, Number(v.need) <= 1);
}
function vaultKick(v, a) {
    if (Number(v.people) < 2)
        return;
    vaultConfirm(v, { act: 'remove', to: a }, `vault_kick ${v.address} ${a}`, Number(v.need) <= 1);
}
/** Имя из заявки: участники видят, кого впускают. */
function joinName(v, a) { const j = (v.joins || []).find((j) => j.key === a); return j?.name ? `${j.name} (${short(a)})` : whose(a); }
function vaultInvite(v) {
    modal(`${mhead(t('VAULT_INVITE_TITLE'))}<div class="mu sm" style="margin-bottom:10px">${t('VAULT_INVITE_HINT')}</div><div class="recv" style="padding:0"><div class="qrbox">${qrSvg(v.address)}</div><div class="mono addr">${esc(v.address)}</div>
   <button class="btn" id="vcopy">${ic('copy', 16)}${t('COPY_ADDRESS')}</button></div>`, true);
    $('cx').onclick = closeModal;
    $('vcopy').onclick = () => navigator.clipboard.writeText(v.address).then(() => toast(t('ADDRESS_COPIED')), () => toast(t('ERR_GENERIC')));
}
function vaultTopUp(v) {
    modal(`${mhead(t('VAULT_TOP_UP'))}<div class="recv" style="padding:0"><div class="qrbox">${qrSvg(v.address)}</div><div class="mono addr">${esc(v.address)}</div>
   <div style="display:flex;gap:8px"><button class="gh" id="vcopy">${ic('copy', 16)}${t('COPY_ADDRESS')}</button><button class="btn" id="vfrom">${t('VAULT_FROM_WALLET')}</button></div></div>`, true);
    $('cx').onclick = closeModal;
    $('vcopy').onclick = () => navigator.clipboard.writeText(v.address).then(() => toast(t('ADDRESS_COPIED')), () => toast(t('ERR_GENERIC')));
    $('vfrom').onclick = () => { closeModal(); go('send'); $('to').value = v.address; $('amt').focus(); };
}
function vaultPay(v) {
    modal(`${mhead(t('VAULT_PAY_TITLE'))}<div class="mu sm">${esc(vaultName(v))}: ${esc(v.balance_nxc)} NXC</div>
   <div class="lbl">${t('SEND_TO')}</div><input class="inp mono" id="vto" placeholder="${t('ADDRESS_PLACEHOLDER')}">
   <div class="lbl">${t('AMOUNT')}</div><div class="amtbox"><input class="inp" id="vamt" placeholder="0.00"><span class="npill">NXC</span></div>
   <div class="err" id="verr"></div><div class="khint">${ic('info', 16)}<span>${t('VAULT_PAY_HINT', v.need)}</span></div>
   <button class="btn" id="vgo" style="width:100%">${t('VAULT_PAY_NEXT')}</button>`, true);
    $('cx').onclick = closeModal;
    $('vgo').onclick = async () => {
        const to = $('vto').value.trim(), sum = $('vamt').value.trim().replace(',', '.').replace(/\s/g, '');
        if (!to || !sum || /\s/.test(to)) {
            $('verr').textContent = t('VAULT_FILL_ALL');
            return;
        }
        const f = await call('wallet', `multi_fee ${v.address} ${to} ${sum}`);
        if (!document.getElementById('verr'))
            return;
        if (!f.ok) {
            $('verr').textContent = vaultWhy(f);
            return;
        }
        vaultConfirm(v, { to: to.toUpperCase(), amount_nxc: sum, fee_nxc: f.fee_nxc }, `multi_pay ${v.address} ${to} ${sum}`, Number(v.need) === 1);
    };
}
function vaultSign(v, q) { vaultConfirm(v, q, `multi_sign ${q.id}`, yes(q.ready) || Number(q.signed) + 1 >= Number(v.need)); }
function vaultWhy(r) {
    const m = { bad_address: 'ERR_BAD_ADDRESS', bad_amount: 'ERR_BAD_AMOUNT', not_enough_funds: 'VAULT_NOT_ENOUGH', same_request: 'VAULT_SAME', bad_request: 'VAULT_GONE', not_stored: 'VAULT_NOT_STORED', node_old: 'VAULT_NODE_OLD', timeout: 'VAULT_TIMEOUT',
        bad_rule: 'VAULT_BAD_RULE', bad_members: 'VAULT_BAD_MEMBERS', no_vault: 'VAULT_NONE', already_member: 'VAULT_ALREADY', vault_full: 'VAULT_FULL', not_member: 'VAULT_NOT_MEMBER' };
    return m[r.error] ? t(m[r.error]) : walletErr(r);
}
/** Последний взгляд перед подписью: адрес целиком. `last` — после неё перевод уходит в сеть. */
function vaultConfirm(v, q, cmd, last) {
    const person = q.act === 'add' || q.act === 'remove';
    const about = person
        ? `<div class="lbl">${t(q.act === 'add' ? 'VAULT_WHO_IN' : 'VAULT_WHO_OUT')}</div>${q.name ? `<b>${esc(q.name)}</b>` : ''}`
        : `<div class="row"><span class="mu">${t('AMOUNT')}</span><b>${esc(q.amount_nxc)} NXC</b></div><div class="row"><span class="mu">${t('FEE')}</span><span>${esc(q.fee_nxc)} NXC</span></div><div class="lbl">${t('SEND_TO')}</div>`;
    modal(`${mhead(t(q.act === 'add' ? 'VAULT_CHECK_IN' : q.act === 'remove' ? 'VAULT_CHECK_OUT' : 'VAULT_CHECK'))}<div class="row"><span class="mu">${t(person ? 'NAV_VAULT' : 'VAULT_FROM')}</span><b>${esc(vaultName(v))}</b></div>
   ${about}<div class="mono addr" style="margin:4px 0 10px;max-width:none">${esc(q.to)}</div>
   <div class="khint">${ic('info', 16)}<span id="vst">${t(person ? (q.act === 'add' ? 'VAULT_IN_HINT' : 'VAULT_OUT_HINT') : last ? 'VAULT_LAST_HINT' : 'VAULT_FIRST_HINT')}</span></div>
   <div class="err" id="verr"></div><button class="btn" id="vgo" style="width:100%">${t(q.act === 'add' ? 'VAULT_LET_IN' : q.act === 'remove' ? 'VAULT_KICK' : last ? 'VAULT_SIGN_SEND' : 'VAULT_SIGN')}</button>`, true);
    $('cx').onclick = closeModal;
    $('vgo').onclick = () => vaultRun(cmd, 'vst', r => {
        closeModal();
        toast(!yes(r.sent) ? t('VAULT_STORED') : person ? t(q.act === 'add' ? 'VAULT_NOW_IN' : 'VAULT_NOW_OUT') : r.seconds !== undefined ? t('DELIVERED_IN', r.seconds) : t('SENT'));
    }, last);
}
async function vaultHistory(v) {
    modal(`${mhead(t('NAV_HISTORY'))}<div id="vh" class="mu sm" style="max-height:50vh;overflow:auto">${t('LOADING')}</div>`, true);
    $('cx').onclick = closeModal;
    const r = await call('wallet', `history 0 50 ${v.address}`), el = document.getElementById('vh');
    if (el) {
        el.className = '';
        el.innerHTML = r.ok ? historyRows(r.items || [], false) || t('NO_HISTORY') : esc(walletErr(r));
    }
}
function vaultRemove(v) {
    modal(`${mhead(t('VAULT_REMOVE_TITLE'))}<div class="mu sm" style="margin-bottom:12px">${t('VAULT_REMOVE_HINT')}</div><button class="btn" id="vgo" style="width:100%">${t('VAULT_REMOVE')}</button>`);
    $('cx').onclick = closeModal;
    $('vgo').onclick = async () => { await call('wallet', `multi_remove ${v.address}`); closeModal(); loadVaults(); };
}
// ---------- майнинг (J-100) ----------
/** Скорости за последние ~80 с — только для графика на экране. */
let rates = [], mineTimer = 0, threadTimer = 0, miniOn = false;
/** Плавное время работы (J-101): майнер сообщает секунды раз в 2 с, а между опросами окно
 * само прибавляет прошедшие секунды — счётчик идёт 1, 2, 3… без скачков. Только показ. */
let upBase = 0, upAt = 0, upTimer = 0;
function upNow() { return upBase + Math.floor((performance.now() - upAt) / 1000); }
function tickUptime() {
    const on = isOn(S.miner);
    for (const id of ['mup', 'mmup']) {
        const el = document.getElementById(id);
        if (el)
            el.textContent = on ? uptime(upNow()) : '—';
    }
}
const isOn = (m) => m.running === true || m.running === 'true';
function mineThreads() {
    const max = Number(S.miner.max_threads) || 1;
    const want = Number(localStorage.getItem('mine_threads')) || Math.max(1, max - 1);
    return Math.min(max, Math.max(1, want));
}
function uptime(sec) {
    const h = Math.floor(sec / 3600), m = Math.floor(sec / 60) % 60, s = sec % 60;
    return h ? t('UPTIME_HMS', h, m, s) : m ? t('UPTIME_MS', m, s) : t('UPTIME_S', s);
}
function spark() {
    if (rates.length < 2)
        return '';
    const max = Math.max(...rates, 1), w = 160, h = 34;
    const pts = rates.map((r, i) => `${(i * w / (rates.length - 1)).toFixed(1)},${(h - 2 - r * (h - 4) / max).toFixed(1)}`).join(' ');
    return `<svg class="spark" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none"><polyline points="${pts}"/></svg>`;
}
function pageMining() {
    const max = Number(S.miner.max_threads) || 1, n = isOn(S.miner) ? Number(S.miner.threads) || mineThreads() : mineThreads();
    $('page').innerHTML = `<div class="mhero card">
    <button class="power" id="pw" title="${t('MINE_TOGGLE')}"><span class="pring"></span>${ic('power', 34)}</button>
    <div class="mhead"><div class="h" id="mst"></div><div class="mu" id="msub"></div><div class="bad sm" id="merr"></div></div>
    <button class="gh minibtn" id="tomini" title="${t('MINI_HINT')}">${ic('mini', 16)}${t('MINI_OPEN')}</button>
   </div>
   <div class="card"><div class="ctitle"><b>${t('MINE_CORES')}</b><b class="badge" id="tn">${t('MINE_CORES_N', n, max)}</b></div>
    <input type="range" id="thr" min="1" max="${max}" value="${n}">
    <div class="mu sm">${t('MINE_CORES_HINT')}</div>
    <div class="lbl">${t('MINE_REWARD_TO')}</div><input class="inp mono" id="mto" placeholder="${t('MINE_REWARD_HINT')}" value="${esc(localStorage.getItem('mine_to:' + S.address) || '')}"></div>
   <div class="tiles">
    <div class="card tile"><div class="mu sm">${t('MINE_SPEED')}</div><div class="tv" id="mrate">—</div><div id="msp"></div></div>
    <div class="card tile"><div class="mu sm">${t('MINE_FOUND')}</div><div class="tv" id="mfound">0</div><div class="mu sm">${t('MINE_FOUND_HINT')}</div></div>
    <div class="card tile"><div class="mu sm">${t('MINE_MATURING')}</div><div class="tv" id="mmat">—</div><div class="mu sm">${t('MINE_MATURING_HINT')}</div></div>
    <div class="card tile"><div class="mu sm">${t('MINE_UPTIME')}</div><div class="tv" id="mup">—</div><div class="mu sm" id="malgo"></div></div>
   </div>
   <div id="votes"></div>
   <div class="card mu sm">${t('MINE_ABOUT')}</div>`;
    loadVotes();
    $('pw').onclick = toggleMining;
    // Адрес награды (J-116: майнер принимает любой) — запоминается для этого кошелька; изменили во время майнинга — перезапуск.
    $('mto').onchange = () => {
        const v = $('mto').value.trim().toUpperCase();
        if (v)
            localStorage.setItem('mine_to:' + S.address, v);
        else
            localStorage.removeItem('mine_to:' + S.address);
        if (isOn(S.miner))
            restartMining();
    };
    $('tomini').onclick = () => setMini(true);
    const thr = $('thr');
    thr.oninput = () => { $('tn').textContent = t('MINE_CORES_N', thr.value, max); };
    // Ядра запоминаются; если майнинг идёт — перезапуск с новым числом (майнер меняет его только так).
    thr.onchange = () => {
        localStorage.setItem('mine_threads', thr.value);
        clearTimeout(threadTimer);
        if (isOn(S.miner))
            threadTimer = window.setTimeout(restartMining, 300);
    };
    drawMining();
    clearInterval(mineTimer);
    mineTimer = window.setInterval(() => { if (S.page !== 'mining' && !miniOn)
        return clearInterval(mineTimer); refreshMining(); }, 2000);
    clearInterval(upTimer);
    upTimer = window.setInterval(tickUptime, 250);
}
let votesAt = 0;
/** Что меняет предложение — простыми словами (название приходит из `params.rs`). */
const VOTE_ABOUT = { 'test-vote': 'VOTE_ABOUT_TEST_VOTE' };
/** Голосование майнеров за обновления сети (SPEC 12): голос ставит наш узел в блоки, которые собирает. */
async function loadVotes() {
    const r = await call('node', 'votes'), box = document.getElementById('votes');
    if (!box)
        return;
    const items = (r.ok && r.items) || [];
    if (!items.length) {
        box.innerHTML = '';
        return;
    }
    const days = (at) => { const m = Math.max(0, Number(at) - Number(r.height)) * Number(r.block_time_secs) / 60; return m < 2880 ? t('VOTE_HOURS', Math.ceil(m / 60)) : t('VOTE_DAYS', Math.ceil(m / 1440)); };
    const about = (v) => VOTE_ABOUT[v.name] ? `<div class="mu sm">${t(VOTE_ABOUT[v.name])}</div>` : '';
    const line = (v) => v.state === 'started' ? t('VOTE_STARTED', v.yes, v.blocks, v.percent, r.need_percent, days(r.window_end))
        : v.state === 'locked_in' ? t('VOTE_LOCKED', days(v.at)) : v.state === 'defined' ? t('VOTE_DEFINED', days(v.at)) : t(v.state === 'active' ? 'VOTE_ACTIVE' : 'VOTE_FAILED');
    box.innerHTML = `<div class="card"><div class="ctitle"><b>${t('VOTE_TITLE')}</b></div><div class="mu sm">${t('VOTE_HINT')}</div>
   ${items.map((v, i) => `<div class="vote"><div class="hmid"><b>${esc(v.name)}</b>${about(v)}<div class="sm">${line(v)}</div>
     ${v.state === 'started' ? `<div class="vbar"><i style="width:${Number(v.percent)}%"></i><u style="left:${Number(r.need_percent)}%"></u></div>` : ''}</div>
     ${v.state === 'started' || v.state === 'defined' ? `<div class="tabs seg"><span class="${yes(v.vote) ? 'on' : ''}" data-vote="${i}:yes">${t('VOTE_YES')}</span><span class="${yes(v.vote) ? '' : 'on'}" data-vote="${i}:no">${t('VOTE_NO')}</span></div>` : ''}</div>`).join('')}</div>`;
    box.querySelectorAll('[data-vote]').forEach(b => b.onclick = async () => {
        const [i, v] = b.dataset.vote.split(':'), a = await call('node', `vote ${items[Number(i)].name} ${v}`);
        toast(a.ok ? t('VOTE_SAVED') : a.text || t('ERR_GENERIC'));
        loadVotes();
    });
}
/** Куда идёт награда майнинга: заданный адрес или этот кошелёк. */
function mineTo() { return localStorage.getItem('mine_to:' + S.address) || S.address; }
async function restartMining() {
    await call('miner', 'stop');
    const r = await call('miner', `start ${mineTo()} ${mineThreads()}`);
    if (!r.ok)
        toast(r.error === 'bad_address' ? t('ERR_MINE_ADDRESS') : r.error === 'not_launched' ? launchNote() : why(r));
    refreshMining();
}
async function toggleMining() {
    const b = document.getElementById('pw');
    if (b)
        b.disabled = true;
    if (isOn(S.miner)) {
        const r = await call('miner', 'stop');
        toast(t('MINE_STOPPED', r.blocks_found ?? 0));
        rates = [];
    }
    else {
        const r = await call('miner', `start ${mineTo()} ${mineThreads()}`);
        if (!r.ok)
            toast(r.error === 'bad_address' ? t('ERR_MINE_ADDRESS') : r.error === 'not_launched' ? launchNote() : why(r));
        else {
            localStorage.setItem('mine_addr', S.address);
            toast(t('MINE_STARTED'));
        }
    }
    if (b)
        b.disabled = false;
    await refreshMining();
}
async function refreshMining() {
    S.miner = await call('miner', 'stats');
    // Новое значение берём, только если оно не меньше показанного — чтобы счётчик не прыгал назад.
    if (isOn(S.miner)) {
        const sec = Number(S.miner.seconds) || 0;
        if (sec >= upNow() || !upAt) {
            upBase = sec;
            upAt = performance.now();
        }
    }
    else
        upAt = 0;
    if (isOn(S.miner)) {
        rates.push(Number(S.miner.hashrate) || 0);
        if (rates.length > 40)
            rates.shift();
    }
    if (S.page === 'mining') {
        drawMining();
        if (Date.now() - votesAt > 20000) {
            votesAt = Date.now();
            loadVotes();
        }
    }
    if (miniOn)
        drawMini();
    renderBar();
}
/** Обновить на экране только числа — без перерисовки всего экрана. */
function drawMining() {
    const m = S.miner, on = isOn(m), el = document.getElementById('pw');
    if (!el)
        return;
    el.classList.toggle('on', on);
    $('mst').textContent = on ? t('MINE_ON') : t('MINE_OFF');
    const other = on && localStorage.getItem('mine_addr') && localStorage.getItem('mine_addr') !== S.address;
    const to = mineTo();
    $('msub').textContent = on ? (other ? t('MINE_OTHER_WALLET') : to !== S.address ? t('MINE_TO_ADDRESS', short(to)) : t('MINE_TO_WALLET', S.name)) : t('MINE_OFF_HINT');
    $('merr').textContent = on && m.error ? t('MINE_NODE_LOST', m.error) : '';
    $('mrate').textContent = on ? t('HASHRATE', Number(m.hashrate || 0).toLocaleString(lang())) : '—';
    $('msp').innerHTML = on ? spark() : '';
    $('mfound').textContent = on ? String(m.blocks_found ?? 0) : '0';
    tickUptime();
    $('malgo').textContent = on && m.algo ? t('MINE_ALGO', m.algo) : '';
    $('mmat').innerHTML = S.balance.ok ? `${amt(S.balance.maturing_nxc)} <small>NXC</small>` : '—';
}
/** Мини-окно (J-101, J-103): отдельное маленькое окно; большое прячется, пока оно открыто. */
async function setMini(on, kind = 'mining') { await invoke('mini', { on, kind }).catch(e => toast(String(e))); }
/** Окно Tauri, в котором открыта страница (перетаскивание, свернуть). */
const thisWindow = () => window.__TAURI__?.window?.getCurrentWindow?.();
/** Запуск страницы в мини-окне: только компактная панель майнинга, без входа и меню. */
async function startMini() {
    miniOn = true;
    document.body.classList.add('miniwin');
    const a = await call('wallet', 'address');
    S.address = a.ok ? String(a.address).toUpperCase() : '';
    $('minipanel').innerHTML = `<div class="mtop" id="mmdrag">${ic('mine', 18)}<span>${t('NAV_MINING')}</span>
     <div class="mbtns"><button class="mx" id="mmexit" title="${t('MINI_EXIT')}">${ic('expand', 15)}</button>
      <button class="mx" id="mmmin" title="${t('MINI_HIDE')}">${ic('minus', 15)}</button>
</div></div>
    <div class="mrate" id="mmrate">—</div>
    <div class="mline mu" id="mmmode"></div>
    <div class="mline mu"><span id="mmfound"></span> · <span id="mmup">—</span></div>
    <button class="mpw" id="mmpw">${ic('power', 16)}<span id="mmpwt"></span></button>`;
    $('mmexit').onclick = () => setMini(false);
    $('mmmin').onclick = () => thisWindow()?.minimize();
    // Перетаскивание за верхнюю полоску (кроме кнопок): окно двигает система, плавно.
    // Пока кнопка мыши зажата — курсор «кулак»; сам перенос окна делает система.
    $('mmdrag').onmousedown = e => {
        if (e.button !== 0 || e.target.closest('button'))
            return;
        document.body.classList.add('grabbing');
        thisWindow()?.startDragging();
    };
    const ungrab = () => document.body.classList.remove('grabbing');
    window.addEventListener('mouseup', ungrab);
    window.addEventListener('blur', ungrab);
    window.addEventListener('mousemove', e => { if (!e.buttons)
        ungrab(); });
    $('mmpw').onclick = async () => { $('mmpw').disabled = true; await toggleMining(); $('mmpw').disabled = false; };
    await refreshMining();
    mineTimer = window.setInterval(refreshMining, 2000);
    upTimer = window.setInterval(tickUptime, 250);
}
function drawMini() {
    const m = S.miner, on = isOn(m), pw = document.getElementById('mmpw');
    if (!pw)
        return;
    pw.classList.toggle('on', on);
    $('mmpwt').textContent = on ? t('MINI_STOP') : t('MINI_START');
    $('mmrate').textContent = on ? t('HASHRATE', Number(m.hashrate || 0).toLocaleString(lang())) : t('MINE_OFF');
    $('mmfound').textContent = t('MINI_BLOCKS', on ? m.blocks_found ?? 0 : 0);
    $('mmmode').textContent = on ? t('MINI_MODE_CPU', m.algo || 'RandomX', m.threads ?? '') : t('MINI_MODE_CPU_OFF');
    tickUptime();
}
// ---------- узел (J-106) ----------
let nodeTimer = 0, nodeInfo = {}, nodeMine = {}, nodePeers = [];
/** Плавное «работает» узла: как у майнинга — между опросами окно само прибавляет секунды. */
let nUpBase = 0, nUpAt = 0;
const nUpNow = () => nUpBase + Math.floor((performance.now() - nUpAt) / 1000);
function tickNodeUp() { for (const id of ['nup', 'mnup']) {
    const el = document.getElementById(id);
    if (el)
        el.textContent = nUpAt ? uptime(nUpNow()) : '—';
} }
async function refreshNode() {
    const [st, ns, me, pe] = await Promise.all([call('node', 'status'), call('node', 'nodes'), call('node', S.address ? `node_status ${S.address}` : 'node_status'), call('node', 'peers')]);
    S.node = st;
    nodeInfo = ns;
    nodeMine = me;
    nodePeers = pe.ok ? pe.peers || [] : [];
    if (st.ok) {
        const u = Number(st.uptime) || 0;
        if (u >= nUpNow() || !nUpAt) {
            nUpBase = u;
            nUpAt = performance.now();
        }
    }
    if (S.page === 'node') {
        drawNode();
        updateKeeper();
    }
    if (MINI === 'node')
        drawMiniNode();
    renderBar();
}
const syncing = (n) => n.syncing === true || n.syncing === 'true';
function pageNode() {
    $('page').innerHTML = `<div class="mhero card">
    <div class="nball" id="nball">${ic('net', 34)}</div>
    <div class="mhead"><div class="h" id="nst"></div><div class="mu" id="nsub"></div><div class="nprog" id="nprog"><i></i></div></div>
    <button class="gh minibtn" id="tomini" title="${t('MINI_HINT_NODE')}">${ic('mini', 16)}${t('MINI_OPEN')}</button>
   </div>
   <div class="tiles">
    <div class="card tile"><div class="mu sm">${t('CHAIN_HEIGHT')}</div><div class="tv" id="nh">—</div><div class="mu sm" id="nhs"></div></div>
    <div class="card tile"><div class="mu sm">${t('PEERS')}</div><div class="tv" id="np">—</div><div class="mu sm">${t('NODE_PEERS_HINT')}</div></div>
    <div class="card tile"><div class="mu sm">${t('KEEPERS')}</div><div class="tv" id="nk">—</div><div class="mu sm" id="nks"></div></div>
    <div class="card tile"><div class="mu sm">${t('MINE_UPTIME')}</div><div class="tv" id="nup">—</div><div class="mu sm" id="nmp"></div></div>
   </div>
   <div class="card"><div class="ctitle"><b>${t('NODE_PEERS_TITLE')}</b></div><div id="npl"></div></div>
   <div class="card" id="keeper"></div>`;
    $('tomini').onclick = () => setMini(true, 'node');
    drawNode();
    drawKeeper();
    refreshNode().then(drawKeeper);
    clearInterval(nodeTimer);
    nodeTimer = window.setInterval(() => { if (S.page !== 'node')
        return clearInterval(nodeTimer); refreshNode(); }, 3000);
    clearInterval(upTimer);
    upTimer = window.setInterval(() => { tickUptime(); tickNodeUp(); }, 250);
}
/** Обновить на экране узла только числа. */
function drawNode() {
    const n = S.node, el = document.getElementById('nball');
    if (!el)
        return;
    const ok = !!n.ok, sync = ok && syncing(n);
    el.className = 'nball ' + (!ok ? 'bad' : sync ? 'warn' : 'good');
    $('nst').textContent = !ok ? t('BAR_NODE_DOWN') : sync ? t('NODE_SYNCING') : t('NODE_OK');
    $('nsub').textContent = !ok ? (n.text || '') : sync ? t('NODE_SYNC_OF', n.height ?? 0, n.best_peer_height ?? 0) : t('NODE_OK_HINT');
    const bar = $('nprog');
    bar.style.display = sync ? '' : 'none';
    if (sync) {
        const best = Number(n.best_peer_height) || 1;
        bar.firstElementChild.style.width = `${Math.min(100, Math.floor(Number(n.height || 0) * 100 / best))}%`;
    }
    $('nh').textContent = ok ? String(n.height) : '—';
    $('nhs').textContent = ok && n.mempool ? t('NODE_MEMPOOL', n.mempool) : t('NODE_MEMPOOL_NONE');
    $('np').textContent = ok ? String(n.peers) : '—';
    $('nk').textContent = nodeInfo.ok ? String(nodeInfo.nodes) : '—';
    $('nks').textContent = nodeInfo.ok ? t('NODE_KEEPERS_PAID', nodeInfo.paid_this_epoch ?? 0) : '';
    $('nmp').textContent = t('NODE_NETWORK', S.info.network || '');
    $('npl').innerHTML = nodePeers.length ? nodePeers.map(p => `<div class="row"><span class="mono">${esc(p.addr)}</span><span class="mu sm">${t('BLOCK_N', esc(p.height))}${p.checked === true || p.checked === 'true' ? ` · <span class="ok">${t('NODE_PEER_CHECKED')}</span>` : ''}</span></div>`).join('') : `<div class="mu sm">${t('NODE_NO_PEERS')}</div>`;
    tickNodeUp();
}
/** «Держатель сети»: бесплатно или с залогом (J-118), регистрация и снятие. Узел регистрируется
 * только на адрес этого кошелька (J-107). Доли пула и залог присылает узел — окно их не считает. */
let keeperKind = 'free';
const yes = (v) => v === true || v === 'true';
/** Своё состояние узла словами (J-120): не оформлен / оформляется / оформлен — с какого блока / работает / выключен. */
function keeperState() {
    const me = nodeMine, kind = t(yes(me.free) ? 'KEEPER_KIND_FREE' : 'KEEPER_KIND_BOND');
    if (!yes(me.registered))
        return yes(me.pending) ? { cls: 'wait', text: t('KEEPER_PENDING') } : { cls: '', text: t('KEEPER_NOT_REGISTERED_YET') };
    const h = Number(me.height) || 0, from = Number(me.eligible_from) || 0, on = yes(me.has_key);
    if (h + 1 < from) {
        const secs = (from - h) * Math.max(1, Number(me.block_time_secs) || 0);
        return { cls: on ? 'wait' : 'off', text: t('KEEPER_WAIT_FROM', kind, from, Math.floor(secs / 3600), Math.floor(secs % 3600 / 60)) + ' ' + t(on ? 'KEEPER_IS_ON' : 'KEEPER_TURN_ON') };
    }
    if (!on)
        return { cls: 'off', text: t('KEEPER_OFF', kind) };
    return { cls: 'ok', text: t('KEEPER_WORKING', kind, t(yes(me.proved_this_epoch) ? 'KEEPER_PROVED_TODAY' : 'KEEPER_WAITS_CHECK'), me.missed ?? 0) };
}
function drawKeeper() {
    const k = document.getElementById('keeper');
    if (!k)
        return;
    const me = nodeMine, ni = nodeInfo;
    keeperSig = [me.registered, me.pending, me.has_key, me.free].join();
    const reg = yes(me.registered), pending = yes(me.pending), isFree = yes(me.free);
    const bond = ni.ok ? `${amt(ni.bond_nxc)} <small>NXC</small>` : '…';
    const days = ni.ok ? t('NODE_EPOCH_BLOCKS', ni.epoch_blocks) : '';
    const st = keeperState();
    const sw = (id, on, label, hint) => `<div class="row"><div><div>${label}</div><div class="mu sm">${hint}</div></div><div class="sw${on ? ' go' : ''}" id="${id}"></div></div>`;
    k.innerHTML = `<div class="ctitle"><div class="h">${ic('shield')}${t('WAY_NODE')}</div></div>
   <div class="kline ${st.cls}">${ic('shield', 16)}<span>${esc(st.text)}</span></div>
   ${reg ? `${sw('kon', yes(me.has_key), t('KEEPER_MY_NODE'), t('KEEPER_MY_NODE_HINT'))}
     ${sw('kauto', keeperAuto, t('KEEPER_AUTO'), t('KEEPER_AUTO_HINT'))}
     ${isFree ? '' : `<div class="row"><span>${t('KEEPER_BOND')}</span><b>${amt(me.bond_nxc)} <small>NXC</small></b></div>`}
     <div class="row"><span>${t('KEEPER_FROM_BLOCK')}</span><b>${esc(me.eligible_from ?? '—')}</b></div>
     <div class="row"><span>${t('KEEPER_PAYOUT')}</span><b class="mono sm">${esc(short(String(me.payout || '')))}</b></div>
     <div style="display:flex;justify-content:flex-end;margin-top:12px"><button class="gh" id="kexit">${t('KEEPER_EXIT')}</button></div>`
        : pending ? '' : `<div class="mu" style="margin:8px 0 10px">${t('KEEPER_ABOUT')}</div>
   <div class="kinds">
    <div class="kind${keeperKind === 'free' ? ' on' : ''}" data-k="free"><div class="kt">${ic('net', 18)}${t('KEEPER_FREE')}</div>
     <div class="kv">${t('KEEPER_FREE_PRICE')}</div><div class="mu sm">${t('KEEPER_FREE_HINT', ni.ok ? ni.free_share : '…')}</div></div>
    <div class="kind${keeperKind === 'bond' ? ' on' : ''}" data-k="bond"><div class="kt">${ic('shield', 18)}${t('KEEPER_BONDED')}</div>
     <div class="kv">${bond}</div><div class="mu sm">${t('KEEPER_BONDED_HINT', ni.ok ? ni.bond_share : '…')}</div></div>
   </div>
   <div class="mu sm" style="margin:8px 0 4px">${keeperKind === 'bond' ? `${t('KEEPER_BOND_HINT')} ` : ''}${days}${ni.ok ? ' ' + t('KEEPER_COUNTS', ni.nodes, ni.free) : ''}</div>
   <div class="row"><span>${t('KEEPER_ADDRESS')}</span><b class="mono sm">${esc(short(S.address))} · ${esc(S.name)}</b></div>
   <div class="lbl">${t('KEEPER_PAYOUT_TO')}</div><input class="inp mono" id="kpay" placeholder="${t('KEEPER_PAYOUT_HINT')}">
   <div style="display:flex;gap:8px;justify-content:flex-end;margin-top:14px"><button class="btn" id="kreg">${ic('shield', 16)}${t(keeperKind === 'free' ? 'KEEPER_REGISTER_FREE' : 'KEEPER_REGISTER')}</button></div>`}`;
    document.querySelectorAll('.kind').forEach(el => el.onclick = () => { keeperKind = el.dataset.k; drawKeeper(); });
    const kr = document.getElementById('kreg');
    if (kr)
        kr.onclick = () => keeperAsk('register');
    const ke = document.getElementById('kexit');
    if (ke)
        ke.onclick = () => keeperAsk('exit');
    const kon = document.getElementById('kon');
    if (kon)
        kon.onclick = async () => {
            const r = yes(me.has_key) ? await call('node', 'node_key_off') : JSON.parse(await invoke('node_on'));
            toast(r.ok ? t(yes(me.has_key) ? 'KEEPER_TURNED_OFF' : 'KEEPER_TURNED_ON') : why(r));
            await refreshNode();
            drawKeeper();
        };
    const ka = document.getElementById('kauto');
    if (ka)
        ka.onclick = async () => { keeperAuto = await invoke('node_auto', { on: !keeperAuto }); drawKeeper(); };
}
/** При опросе: сменилось состояние (оформлен, включён…) — перерисовать блок; иначе только строку
 * состояния — чтобы не стереть набранный адрес выплат. */
let keeperSig = '';
function updateKeeper() {
    const me = nodeMine, sig = [me.registered, me.pending, me.has_key, me.free].join();
    if (sig !== keeperSig) {
        keeperSig = sig;
        return drawKeeper();
    }
    const line = document.querySelector('#keeper .kline');
    if (!line)
        return;
    const st = keeperState();
    line.className = 'kline ' + st.cls;
    const span = line.querySelector('span');
    if (span)
        span.textContent = st.text;
}
/** Автозапуск своего узла (метка `node_auto`, общая с лаунчером). */
let keeperAuto = false;
/** После входа: автозапуск включён и узел этого кошелька оформлен — включить его (J-120). */
async function nodeAutostart() {
    keeperAuto = await invoke('node_auto', {}).catch(() => false);
    if (!keeperAuto)
        return;
    const st = await call('node', `node_status ${S.address}`);
    if (yes(st.registered) && !yes(st.has_key)) {
        const r = JSON.parse(await invoke('node_on'));
        if (r.ok)
            toast(t('KEEPER_AUTO_STARTED'));
    }
}
function keeperAsk(what) {
    const payEl = document.getElementById('kpay'), pay = payEl ? payEl.value.trim() : '';
    const free = keeperKind === 'free';
    const text = what === 'exit' ? t('KEEPER_CONFIRM_EXIT') : free ? t('KEEPER_CONFIRM_FREE', nodeInfo.free_share ?? '') : t('KEEPER_CONFIRM_REG', nice(nodeInfo.bond_nxc));
    const title = what === 'exit' ? t('KEEPER_EXIT') : t(free ? 'KEEPER_REGISTER_FREE' : 'KEEPER_REGISTER');
    modal(`<div class="h" style="margin-bottom:10px">${ic('shield')}${title}</div>
   <div class="mu">${text}</div>
   <div class="row" style="margin-top:8px"><span>${t('KEEPER_ADDRESS')}</span><b class="mono sm">${esc(short(S.address))}</b></div>
   ${what === 'register' ? `<div class="row"><span>${t('KEEPER_PAYOUT')}</span><b class="mono sm">${pay ? esc(short(pay.toUpperCase())) : t('KEEPER_PAYOUT_SELF')}</b></div>` : ''}
   <div class="err" id="kerr"></div>
   <div style="display:flex;gap:8px;justify-content:flex-end;margin-top:12px"><button class="gh" id="kno">${t('CANCEL')}</button><button class="btn" id="kyes">${t('CONFIRM')}</button></div>`);
    $('kno').onclick = closeModal;
    $('kyes').onclick = async () => {
        $('kyes').disabled = true;
        // Адрес выплат — вторым словом после своего адреса (`node_register[_free] <свой> <выплаты>`).
        const reg = free ? 'node_register_free' : 'node_register';
        const cmd = what === 'exit' ? 'node_exit' : pay ? `${reg} ${S.address} ${pay}` : reg;
        const r = await call('wallet', cmd);
        if (!r.ok) {
            const m = { bad_address: 'ERR_BAD_ADDRESS', not_own_key: 'KEEPER_NOT_OWN', not_enough_funds: 'ERR_NOT_ENOUGH' };
            $('kerr').textContent = m[r.error] ? t(m[r.error]) : walletErr(r);
            $('kyes').disabled = false;
            return;
        }
        if (what === 'register')
            await invoke('node_on').catch(() => { });
        else
            await call('node', 'node_key_off');
        closeModal();
        toast(what === 'register' ? t('KEEPER_REG_SENT') : t('KEEPER_EXIT_SENT'));
        await refreshNode();
        drawKeeper();
    };
}
/** Мини-окно узла (J-106): состояние сети, высота, пиры, держатели, время работы. */
async function startMiniNode() {
    miniOn = true;
    document.body.classList.add('miniwin');
    const a = await call('wallet', 'address');
    S.address = a.ok ? String(a.address).toUpperCase() : '';
    $('minipanel').innerHTML = `<div class="mtop" id="mmdrag">${ic('net', 18)}<span>${t('NAV_NODE')}</span>
     <div class="mbtns"><button class="mx" id="mmexit" title="${t('MINI_EXIT')}">${ic('expand', 15)}</button>
      <button class="mx" id="mmmin" title="${t('MINI_HIDE')}">${ic('minus', 15)}</button></div></div>
    <div class="mrate" id="mnst">—</div>
    <div class="mline mu" id="mnl1"></div>
    <div class="mline mu"><span id="mnl2"></span> · <span id="mnup">—</span></div>
    <div class="mkeep" id="mnkeep"></div>`;
    $('mmexit').onclick = () => setMini(false);
    $('mmmin').onclick = () => thisWindow()?.minimize();
    $('mmdrag').onmousedown = e => {
        if (e.button !== 0 || e.target.closest('button'))
            return;
        document.body.classList.add('grabbing');
        thisWindow()?.startDragging();
    };
    const ungrab = () => document.body.classList.remove('grabbing');
    window.addEventListener('mouseup', ungrab);
    window.addEventListener('blur', ungrab);
    await refreshNode();
    nodeTimer = window.setInterval(refreshNode, 3000);
    upTimer = window.setInterval(tickNodeUp, 250);
}
function drawMiniNode() {
    const n = S.node, el = document.getElementById('mnst');
    if (!el)
        return;
    const ok = !!n.ok, sync = ok && syncing(n);
    el.textContent = !ok ? t('BAR_NODE_DOWN') : sync ? t('NODE_SYNCING') : t('NODE_OK');
    el.className = 'mrate ' + (!ok ? 'bad' : sync ? 'ac' : '');
    $('mnl1').textContent = ok ? `${t('BAR_HEIGHT')} ${n.height} · ${t('BAR_PEERS', n.peers)}` : '';
    $('mnl2').textContent = t('BAR_KEEPERS', nodeInfo.ok ? nodeInfo.nodes : '…');
    const reg = yes(nodeMine.registered), on = reg && yes(nodeMine.has_key);
    $('mnkeep').innerHTML = `${ic('shield', 14)} ${!reg ? t(yes(nodeMine.pending) ? 'KEEPER_PENDING_SHORT' : 'KEEPER_NO_KEY') : on ? t('KEEPER_ON_SHORT') : t('KEEPER_OFF_SHORT')}`;
    $('mnkeep').className = 'mkeep' + (on ? ' on' : '');
    tickNodeUp();
}
function pageInfo() {
    const n = S.node, i = S.info;
    $('page').innerHTML = `<div class="card"><div class="h"><span class="ac">ⓘ</span>Cynix ${esc(i.version)}</div>
   <div class="row"><span>${t('NETWORK')}</span><b>${i.network === 'testnet' ? t('TESTNET_NOTE') : esc(netName())}</b></div>
   <div class="row"><span>${t('CHAIN_HEIGHT')}</span><b>${esc(n.height ?? '…')}</b></div>
   <div class="row"><span>${t('PEERS')}</span><b>${esc(n.peers ?? '…')}</b></div>
   <div class="row"><span>${t('KEEPERS')}</span><b>${esc(n.nodes ?? '…')}</b></div>
   <div class="row"><span>${t('DATA_DIR')}</span><b class="mono">${esc(i.dir)}</b></div></div>
   <div class="card mu sm">${t('LOGS_HINT')}</div>`;
}
function pageSettings() {
    if (WEB)
        return webSettings();
    const dark = document.body.classList.contains('dark');
    const sw = (id, label, hint) => `<div class="row"><div><div>${label}</div><div class="mu sm">${hint}</div></div><div class="sw" id="${id}"></div></div>`;
    $('page').innerHTML = `<div class="card"><b>${t('APPEARANCE')}</b><div class="row"><span>${t('THEME')}</span><div class="tabs"><span class="${dark ? 'on' : ''}" id="td">${t('THEME_DARK')}</span><span class="${dark ? '' : 'on'}" id="tl">${t('THEME_LIGHT')}</span></div></div>
   <div class="row"><span>${t('LANGUAGE')}</span>${langPick()}</div></div>
   <div class="card"><b>${t('NETWORK')}</b><div class="row"><div class="mu sm" style="max-width:60%">${t(isMain() ? 'NET_MAIN_HINT' : 'NET_TEST_HINT')}</div>${netTabs()}</div>
    ${launchNote() ? `<div class="sm ac">${launchNote()}</div>` : ''}</div>
   <div class="card"><b>${t('NAV_NODE')}</b>
    ${sw('sbg', t('SET_BACKGROUND'), t('SET_BACKGROUND_HINT'))}
    <div class="mu sm" id="sbgnow" style="margin:-2px 0 6px"></div>
    ${sw('snotify', t('SET_NOTIFY'), t('SET_NOTIFY_HINT'))}</div>
   <div class="card"><b>${t('WALLET_DEFAULT_NAME')}</b><div class="row"><span>${t('LOG_OUT_WALLET')}</span><button class="gh" id="out">${t('LOG_OUT')}</button></div></div>`;
    $('td').onclick = () => { setTheme('dark'); pageSettings(); };
    $('tl').onclick = () => { setTheme('light'); pageSettings(); };
    $('out').onclick = logout;
    bindNetTabs();
    bindLang();
    drawBgNotify();
    $('sbg').onclick = async () => {
        const on = $('sbg').classList.contains('go');
        if (on && yes(S.info.service)) {
            // Выключаем, а узел сейчас работает в фоне: спросить, остановить ли его при закрытии окна.
            modal(`<div class="h" style="margin-bottom:10px">${t('SET_BACKGROUND')}</div><div class="mu">${t('SET_BG_STOP_ASK')}</div>
       <div style="display:flex;gap:8px;justify-content:flex-end;margin-top:14px"><button class="gh" id="bgkeep">${t('SET_BG_KEEP')}</button><button class="btn" id="bgstop">${t('SET_BG_STOP')}</button></div>`);
            $('bgkeep').onclick = async () => { await invoke('background', { on: false, stopNow: false }); closeModal(); drawBgNotify(); toast(t('SET_BG_OFF')); };
            $('bgstop').onclick = async () => { await invoke('background', { on: false, stopNow: true }); closeModal(); drawBgNotify(); toast(t('SET_BG_OFF_STOP')); };
            return;
        }
        await invoke('background', { on: !on, stopNow: false });
        drawBgNotify();
        toast(t(on ? 'SET_BG_OFF' : 'SET_BG_ON'));
    };
    $('snotify').onclick = async () => {
        const on = $('snotify').classList.contains('go');
        const r = await call('node', on ? 'notify off' : 'notify on');
        if (r.ok && !on)
            await call('node', `watch ${S.address}`);
        drawBgNotify();
        toast(r.ok ? t(on ? 'SET_NOTIFY_OFF' : 'SET_NOTIFY_ON') : why(r));
    };
}
/** Майнинг на сайте (J-142): отдельная страница без ключей, ей передаётся только адрес. Кнопка есть, пока
 *  сеть сама говорит, что телефону это по силам. */
let webMine = false;
async function loadWebMine() {
    if (!WEB?.mine)
        return;
    const r = await fetch(new URL('api/status', new URL(WEB.gateway || '.', location.href))).then(x => x.json()).catch(() => null);
    const was = webMine;
    if (r)
        webMine = r.ok === true && r.phone_mining === true;
    if (was !== webMine && S.page === 'wallet') {
        const g = document.getElementById('gift');
        if (g) {
            g.innerHTML = giftCard();
            bindGift();
        }
    }
    if (was !== webMine && (S.page === 'receive' || S.page === 'settings') && S.address)
        PAGES[S.page]();
}
const webMineCard = () => webMine ? `<div class="way" id="wmine"><div class="hic c-ac">${ic('pick', 18)}</div><div><b>${t('WAY_MINING')}</b><div class="mu sm">${t('WEB_MINE_HINT')}</div></div></div>` : '';
function bindWebMine() {
    const el = document.getElementById('wmine');
    if (el)
        el.onclick = openWebMine;
}
const openWebMine = () => { window.open(new URL(WEB.mine, location.href).href + `#${S.address.toUpperCase()}/${curLang}`, '_blank', 'noopener'); };
/** Подарок к запуску (SPEC 3.8, J-153): условия и отметки даёт шлюз тестовой сети; у других шлюзов карточки нет. */
let gift = null;
const giftUrl = (rest = '') => new URL('api/gift' + rest, new URL(WEB.nets.testnet || '.', location.href)).href;
async function loadGift() {
    if (!WEB || !S.address)
        return;
    const who = S.address, r = await fetch(giftUrl('/' + who)).then(x => x.json()).catch(() => null);
    if (who !== S.address || !r?.ok || !r.until)
        return;
    const was = JSON.stringify(gift);
    gift = { ...r, who };
    const el = document.getElementById('gift');
    if (el && was !== JSON.stringify(gift)) {
        el.innerHTML = giftCard();
        bindGift();
    }
}
function giftCard() {
    if (!gift || gift.who !== S.address)
        return '';
    // В основной сети — напоминание, пока не пришёл первый блок.
    if (isMain())
        return gift.main && !(Number(S.node.height) > 0) ? `<div class="card"><b class="ok">${t('GIFT_TITLE', gift.amount)}</b><div class="mu sm" style="margin-top:6px">${t('GIFT_WAIT', gift.amount)}</div></div>` : '';
    if (gift.main)
        return `<div class="card"><b class="ok">${t('GIFT_DONE')}</b><div class="mu sm" style="margin:6px 0">${t('GIFT_DONE_TEXT', gift.amount)}</div><div class="mono sm" style="word-break:break-all">${esc(gift.main)}</div>${others.some(w => w.address === gift.main) ? `<button class="gh" id="giftopen" style="width:100%;margin-top:10px">${t('GIFT_OPEN')}</button>` : ''}</div>`;
    if (!yes(gift.open))
        return '';
    const mined = gift.blocks >= gift.need_blocks, sent = gift.sends >= gift.need_sends, ready = mined && sent, until = new Date(gift.until * 1000).toLocaleString(lang(), { day: 'numeric', month: 'long', hour: '2-digit', minute: '2-digit' });
    return `<div class="card"><b class="ac">${t('GIFT_TITLE', gift.amount)}</b><div class="mu sm" style="margin:6px 0">${t('GIFT_TEXT', gift.need_blocks, gift.need_sends, esc(until), gift.amount)}</div>
    <div class="row"><span class="${mined ? 'ok' : ''}">${t('GIFT_BLOCKS', Math.min(gift.blocks, gift.need_blocks), gift.need_blocks)}</span><span class="mu sm">${t('GIFT_PLACES', gift.taken, gift.places)}</span></div>
    <div class="row"><span class="${sent ? 'ok' : ''}">${t('GIFT_SENDS', Math.min(gift.sends, gift.need_sends), gift.need_sends)}</span></div>${mined && !sent ? `<div class="mu sm" style="margin:2px 0 10px">${t('GIFT_HINT')}</div>` : ''}
    ${ready ? `<button class="btn" id="giftgo" style="width:100%">${t('GIFT_CREATE')}</button>` : mined ? `<button class="btn" id="giftsend" style="width:100%">${t('SEND')}</button>` : webMine ? `<button class="btn" id="giftmine" style="width:100%">${t('GIFT_MINE')}</button>` : ''}</div>`;
}
function bindGift() {
    const m = document.getElementById('giftmine'), g = document.getElementById('giftgo');
    if (m)
        m.onclick = openWebMine;
    const o = document.getElementById('giftopen'), w = others.find(w => w.address === gift?.main);
    if (o && w)
        o.onclick = () => { if (S.sending)
            return toast(t('WAIT_TRANSFER')); invoke('open_other', { net: w.net, path: w.path }); };
    const s = document.getElementById('giftsend');
    if (s)
        s.onclick = () => go('send');
    if (g)
        g.onclick = () => { if (S.sending)
            return toast(t('WAIT_TRANSFER')); showCreate(true); };
}
/** Слова записаны: сохранить файл, затем записать адрес в список. Не вышло — кошелёк остаётся, заявку можно повторить. */
async function giftSaved(c, name, raffleOnly = false) {
    const path = await invoke('gift_save', { title: name || t('NET_MAIN'), address: c.address, file: fileName(name || 'main'), data: c.file });
    await loadWallets();
    await webSaveStep(path);
    if (raffleOnly) {
        unlockScreen();
        return go('raffle');
    }
    const send = async () => {
        lockBox(`<div class="mu">${t('GIFT_SENDING')}</div>`);
        const r = await fetch(giftUrl(), { method: 'post', body: c.claim }).then(x => x.json()).catch(() => ({ ok: false, error: 'node_offline' }));
        if (r.ok) {
            unlockScreen();
            await loadGift();
            go('wallet');
            return toast(t('GIFT_DONE'));
        }
        const e = { gift_early: 'GIFT_ERR_EARLY', gift_full: 'GIFT_ERR_FULL', gift_closed: 'GIFT_ERR_FULL', gift_many: 'GIFT_ERR_MANY', gift_used: 'GIFT_ERR_USED' };
        lockBox(`<div class="bad">${e[r.error] ? t(e[r.error]) : walletErr(r)}</div><button class="btn" style="width:100%;margin-top:12px" id="go">${t('GIFT_RETRY')}</button>
     <div style="margin-top:12px"><span class="lk" id="back">${t('BACK')}</span></div>`);
        $('go').onclick = send;
        $('back').onclick = unlockScreen;
    };
    await send();
}
// ---------- розыгрыш к запуску (SPEC 3.9, J-158) ----------
let raffle = null, raffleMine = {}, spinning = 0;
/** Цвет — от адреса, а не от номера: иначе с каждым новым участником сектора перекрашивались бы. */
const sector = (main) => main === raffleMain() ? 'var(--ac)' : `hsl(${[...main].reduce((h, c) => (h * 31 + c.charCodeAt(0)) % 360, 7)} 45% 42%)`;
const raffleMain = () => isMain() ? S.address.toUpperCase() : String(raffleMine.main || '');
const raffleSeen = () => !!raffle?.seed && localStorage.getItem('raffle_seen') === raffle.seed;
const place = (n) => ['🥇', '🥈', '🥉'][n] || '';
const when = (ts) => new Date(ts * 1000).toLocaleString(lang(), { day: 'numeric', month: 'long', hour: '2-digit', minute: '2-digit' });
async function loadRaffle() {
    if (!WEB || !S.address)
        return;
    const who = S.address, r = await fetch(new URL('api/raffle', new URL(WEB.nets.testnet || '.', location.href))).then(x => x.json()).catch(() => null);
    if (who !== S.address || !r?.ok || !r.seed_hash)
        return;
    const mine = isMain() ? {} : await call('wallet', 'raffle');
    if (who !== S.address)
        return;
    // Хеш запоминаем при первой встрече: подмену сида вместе с хешем эта страница заметит.
    if (!localStorage.getItem('raffle_hash'))
        localStorage.setItem('raffle_hash', r.seed_hash);
    const was = JSON.stringify([raffle, raffleMine]);
    raffle = r;
    if (isMain() || mine.ok)
        raffleMine = mine;
    if (was === JSON.stringify([raffle, raffleMine]) || spinning)
        return;
    const el = document.getElementById('rfcard');
    if (el) {
        el.innerHTML = raffleCard();
        bindRaffleCard();
    }
    if (S.page === 'raffle')
        pageRaffle();
}
function raffleCard() {
    if (!raffle || (isMain() && !raffle.list.some((x) => x.main === raffleMain())))
        return '';
    const p = raffle.prizes, text = yes(raffle.done) ? t(raffleSeen() ? 'RF_WAIT' : 'RF_READY') : t('RF_TEXT', p[0], p[1], p[2]);
    return `<div class="card"><b class="ac">${t('RF_TITLE')}</b><div class="mu sm" style="margin:6px 0">${text}</div>${yes(raffle.done) ? '' : `<div class="sm">${t('RF_PEOPLE', raffle.list.length, raffle.places)} · ${t('RF_UNTIL', esc(when(raffle.until)))}</div>`}
    <button class="btn" id="rfopen" style="width:100%;margin-top:6px">${t(yes(raffle.done) && !raffleSeen() ? 'RF_WATCH' : 'RF_OPEN')}</button></div>`;
}
function bindRaffleCard() { const b = document.getElementById('rfopen'); if (b)
    b.onclick = () => go('raffle'); }
/** Колесо: `parts` — [номер, адрес, вес]; начало первого сектора — вверху, по часовой стрелке. */
function wheel(parts) {
    const total = parts.reduce((a, x) => a + x[2], 0), R = 150, at = (k, r) => `${(R + r * Math.sin(2 * Math.PI * k)).toFixed(2)} ${(R - r * Math.cos(2 * Math.PI * k)).toFixed(2)}`;
    let from = 0, out = '';
    for (const [, main, w] of parts) {
        const k = w / total, to = from + k, c = sector(main), mid = (from + to) / 2;
        if (k > 0.9999)
            out += `<circle cx="${R}" cy="${R}" r="146" fill="${c}"/>`;
        else if (k > 0)
            out += `<path d="M${R} ${R}L${at(from, 146)}A146 146 0 ${k > .5 ? 1 : 0} 1 ${at(to, 146)}Z" fill="${c}" stroke="var(--card)" stroke-width="${parts.length > 40 ? .5 : 1.5}"/>`;
        if (k > .045) {
            const a = mid * 360 - 90, [x, y] = at(mid, 97).split(' ');
            out += `<text x="${x}" y="${y}" fill="#fff" font-size="11" text-anchor="middle" dominant-baseline="middle" transform="rotate(${mid > .5 ? a + 180 : a} ${x} ${y})">${esc(short(main))}</text>`;
        }
        from = to;
    }
    return out;
}
const parts = (without = []) => raffle.list.map((x, i) => [i, x.main, Number(x.amount)]).filter((x) => !without.includes(x[0]));
const bytes = (h) => Uint8Array.from(h.match(/../g) || [], x => parseInt(x, 16));
const sha = async (b) => new Uint8Array(await crypto.subtle.digest('SHA-256', b));
/** Тот же расчёт, что `nxc-wallet/src/raffle.rs`: точка на колесе — первые 8 байт SHA-256(сид ‖ место). */
async function raffleDraw(seed, list) {
    const left = list.map((x, i) => ({ i, a: BigInt(x.amount) })), out = [];
    for (let n = 1; n <= Math.min(3, list.length); n++) {
        const h = await sha(Uint8Array.from([...bytes(seed), n]));
        const point = h.slice(0, 8).reduce((a, b) => a << 8n | BigInt(b), 0n);
        let at = point * left.reduce((a, x) => a + x.a, 0n) >> 64n, k = 0;
        while (at >= left[k].a)
            at -= left[k++].a;
        out.push({ i: left.splice(k, 1)[0].i, at: Number(point) / 2 ** 64, turn: h[8] / 255 });
    }
    return out;
}
/** Кручение. Где остановиться — решил сид; положение зависит только от времени, поэтому у всех устройств оно одно. */
async function spin() {
    const me = ++spinning, g = () => document.getElementById('rfw'), alive = () => me === spinning && S.page === 'raffle' && !!g();
    const frames = (ms, f) => new Promise(done => { const t0 = performance.now(); const step = (now) => { if (!alive())
        return done(); const k = Math.min(1, Math.max(0, (now - t0) / ms)); f(k); if (k < 1)
        requestAnimationFrame(step);
    else
        done(); }; requestAnimationFrame(step); });
    const gone = [], won = await raffleDraw(raffle.seed, raffle.list);
    $('rfres').innerHTML = '';
    $('rfact').innerHTML = '';
    for (const [n, w] of won.entries()) {
        if (!alive())
            break;
        const el = g();
        el.innerHTML = wheel(parts(gone));
        const end = 360 * (6 + Math.round(3 * w.turn)) + 360 * (1 - w.at);
        await frames(8000 + 3000 * w.turn, k => el.setAttribute('transform', `rotate(${end * (1 - (1 - k) ** 4)} 150 150)`));
        if (!alive())
            break;
        $('rfres').innerHTML += raffleRow(n, w.i);
        await frames(1500, () => { });
        // Сектор победителя сжимается, остальные занимают его место.
        if (n + 1 < won.length)
            await frames(900, k => { el.innerHTML = wheel(parts(gone).map(x => x[0] === w.i ? [x[0], x[1], x[2] * (1 - k)] : x)); });
        gone.push(w.i);
    }
    if (me !== spinning)
        return;
    const finished = alive() && gone.length === won.length;
    spinning = 0;
    if (finished) {
        localStorage.setItem('raffle_seen', raffle.seed);
        pageRaffle();
    }
}
const raffleRow = (n, i) => { const m = raffle.list[i].main; return `<div class="row"><span>${place(n)} ${esc(short(m))}${m === raffleMain() ? ` <b class="ac">${t('RF_YOU')}</b>` : ''}</span><b>${raffle.prizes[n]} NXC</b></div>`; };
async function raffleCheck() {
    const w = await raffleDraw(raffle.seed, raffle.list), h = Array.from(await sha(bytes(raffle.seed)), b => b.toString(16).padStart(2, '0')).join('');
    const ok = h === raffle.seed_hash && h === localStorage.getItem('raffle_hash') && JSON.stringify(w.map(x => x.i)) === JSON.stringify(raffle.won);
    $('rfok').innerHTML = `<div class="${ok ? 'ok' : 'bad'}" style="margin-top:8px">${t(ok ? 'RF_CHECK_OK' : 'RF_CHECK_BAD')}</div><div class="mono sm mu" style="word-break:break-all;margin-top:4px">SHA-256(${esc(raffle.seed)}) = ${h}</div>`;
}
function pageRaffle() {
    if (!raffle) {
        $('page').innerHTML = `<div class="card mu">…</div>`;
        loadRaffle();
        return;
    }
    const r = raffle, p = r.prizes, done = yes(r.done), seen = raffleSeen(), main = raffleMain(), total = r.list.reduce((a, x) => a + Number(x.amount), 0);
    const pct = (a) => (100 * a / total).toFixed(a / total < .1 ? 2 : 1), mine = r.list.find((x) => x.main === main), mains = others.filter(w => w.net === 'mainnet');
    const typed = document.getElementById('rfsum')?.value || '', chosen = document.getElementById('rfmain')?.value;
    const form = done || !yes(r.open) ? '' : isMain() ? '' : !raffleMine.main && !mains.length
        ? `<div class="card"><div class="mu sm" style="margin-bottom:10px">${t('RF_NEED_MAIN')}</div><button class="btn" id="rfnew" style="width:100%">${t('GIFT_CREATE')}</button></div>`
        : `<div class="card"><div class="lbl" style="margin-top:0">${t('RF_AMOUNT')}</div><input class="inp" id="rfsum" inputmode="decimal" placeholder="${esc(r.min)}" value="${esc(typed)}">
       <div class="lbl">${t('RF_PRIZE_TO')}</div>${raffleMine.main ? `<div class="mono sm" style="word-break:break-all">${esc(raffleMine.main)}</div>` : `<select class="inp" id="rfmain">${mains.map(w => `<option value="${esc(w.address)}"${w.address === chosen ? ' selected' : ''}>${esc(w.name || t('NO_NAME'))} · ${esc(short(w.address))}</option>`).join('')}</select>`}
       <div class="err" id="rferr"></div><button class="btn" id="rfgo" style="width:100%">${t(raffleMine.main ? 'RF_ADD' : 'RF_JOIN')}</button></div>`;
    const state = done ? (seen ? t('RF_WAIT') : t('RF_READY')) : yes(r.open) ? `${t('RF_TEXT', p[0], p[1], p[2])}<div style="margin-top:6px">${t('RF_UNTIL', esc(when(r.until)))}</div>` : t('RF_SOON');
    $('page').innerHTML = `<div class="card"><div class="ctitle"><b>${t('RF_TITLE')}</b><span class="link" id="rfback">${t('BACK')}</span></div><div class="mu sm">${state}</div>
     <div style="text-align:center;margin:12px 0"><svg viewBox="0 -12 300 312" style="width:min(100%,340px)"><g id="rfw">${r.list.length ? wheel(parts()) : '<circle cx="150" cy="150" r="146" fill="var(--line)"/>'}</g>
       <circle cx="150" cy="150" r="148" fill="none" stroke="var(--ac)" stroke-width="4"/><circle cx="150" cy="150" r="42" fill="var(--card)" stroke="var(--ac)" stroke-width="3"/><text x="150" y="151" fill="var(--tx)" font-size="22" font-weight="600" text-anchor="middle" dominant-baseline="middle">${r.list.length}</text>
       <path d="M150 20L140 -8L160 -8Z" fill="var(--tx)" stroke="var(--card)" stroke-width="2"/></svg></div>
     <div id="rfres">${done && seen ? r.won.map((i, n) => raffleRow(n, i)).join('') : ''}</div>
     ${mine ? `<div class="row"><span class="ac">${t('RF_MINE')}</span><b>${esc(mine.amount / 1e8)} NXC · ${pct(Number(mine.amount))}%</b></div>` : ''}
     <div id="rfact">${done && r.list.length ? `<button class="${seen ? 'gh' : 'btn'}" id="rfspin" style="width:100%;margin-top:8px">${t(seen ? 'RF_AGAIN' : 'RF_WATCH')}</button>${seen ? `<button class="btn" id="rfcheck" style="width:100%;margin-top:8px">${t('RF_CHECK')}</button>` : ''}` : ''}</div><div id="rfok"></div></div>
   ${form}
   <div class="card"><b>${t('RF_PEOPLE', r.list.length, r.places)}</b>${r.list.length ? [...r.list.entries()].sort((a, b) => b[1].amount - a[1].amount).map(([, x]) => `<div class="row"><span><span style="display:inline-block;width:10px;height:10px;border-radius:3px;background:${sector(x.main)};margin-right:7px"></span>${esc(short(x.main))}${x.main === main ? ` <b class="ac">${t('RF_YOU')}</b>` : ''}</span><span class="mu sm">${esc(x.amount / 1e8)} NXC · ${pct(Number(x.amount))}%</span></div>`).join('') : `<div class="mu sm" style="margin-top:6px">${t('RF_EMPTY')}</div>`}</div>
   <div class="card"><b>${t('RF_SEED_HASH')}</b><div class="mono sm" style="word-break:break-all;margin:6px 0">${esc(r.seed_hash)}</div><div class="mu sm">${t('RF_SEED_HINT')}</div></div>`;
    $('rfback').onclick = () => go('wallet');
    const on = (id, f) => { const e = document.getElementById(id); if (e)
        e.onclick = f; };
    on('rfspin', spin);
    on('rfcheck', raffleCheck);
    on('rfnew', () => showCreate('raffle'));
    on('rfgo', raffleJoin);
}
async function raffleJoin() {
    const b = $('rfgo'), sum = $('rfsum').value.trim().replace(',', '.'), to = document.getElementById('rfmain')?.value || raffleMine.main;
    if (!/^\d+(\.\d+)?$/.test(sum)) {
        $('rferr').textContent = t('ERR_BAD_AMOUNT');
        return;
    }
    if (S.sending)
        return toast(t('WAIT_TRANSFER'));
    b.disabled = true;
    b.textContent = '…';
    S.sending = true;
    const r = await call('wallet', `raffle ${sum} ${to}`);
    S.sending = false;
    if (!r.ok) {
        const m = { bad_amount: 'ERR_BAD_AMOUNT', not_enough_funds: 'ERR_NOT_ENOUGH', node_offline: 'ERR_NODE_OFFLINE', raffle_closed: 'RF_SOON' };
        b.disabled = false;
        b.textContent = t(raffleMine.main ? 'RF_ADD' : 'RF_JOIN');
        $('rferr').textContent = r.error === 'raffle_small' ? t('RF_SMALL', raffle.min) : m[r.error] ? t(m[r.error]) : why(r);
        return;
    }
    $('rfsum').value = '';
    toast(t('RF_JOINED'));
    raffleMine = {};
    poll();
    await loadRaffle();
    pageRaffle();
    window.setTimeout(loadRaffle, 7000);
}
function webSettings() {
    const dark = document.body.classList.contains('dark');
    $('page').innerHTML = `<div class="card"><b>${t('WEB_COPY')}</b><div class="mu sm" style="margin:6px 0 10px">${t('WEB_CACHE_WARN')}</div>
    <button class="btn" id="dl">${t('WEB_SAVE_FILE')}</button> <span class="sm ${webSaved() ? 'ok' : 'bad'}">${t(webSaved() ? 'WEB_COPY_YES' : 'WEB_COPY_NO')}</span></div>
   <div class="card"><b>${t('APPEARANCE')}</b><div class="row"><span>${t('THEME')}</span><div class="tabs"><span class="${dark ? 'on' : ''}" id="td">${t('THEME_DARK')}</span><span class="${dark ? '' : 'on'}" id="tl">${t('THEME_LIGHT')}</span></div></div>
   <div class="row"><span>${t('LANGUAGE')}</span>${langPick()}</div></div>
   <div class="card"><div class="row"><span>${t('NETWORK')}</span>${netTabs()}</div>${launchNote() ? `<div class="sm ac">${launchNote()}</div>` : ''}
    ${WEB.blocks ? `<div class="row"><span>${t('WEB_BLOCKS')}</span><a class="link" href="${esc(WEB.blocks)}" target="_blank" rel="noopener">${esc(new URL(WEB.blocks).host)}</a></div>` : ''}
    <div class="row"><span>${t('LOG_OUT_WALLET')}</span><button class="gh" id="out">${t('LOG_OUT')}</button></div></div>
   ${webMineCard()}
   <div class="card mu sm">${t('WEB_SMALL_SUMS')}</div>`;
    bindWebMine();
    bindNetTabs();
    $('td').onclick = () => { setTheme('dark'); webSettings(); };
    $('tl').onclick = () => { setTheme('light'); webSettings(); };
    $('out').onclick = logout;
    $('dl').onclick = async () => { if (await webDownload() !== 'cancelled') {
        localStorage.setItem(savedKey + webFile(), '1');
        webSettings();
    } };
    bindLang();
}
/** Переключатели «узел в фоне» и «уведомления» — по настоящему состоянию (метка в папке, ответ узла). */
async function drawBgNotify() {
    const [bg, nt] = await Promise.all([invoke('background', {}).catch(() => false), call('node', 'notify status')]);
    const a = document.getElementById('sbg'), b = document.getElementById('snotify'), now = document.getElementById('sbgnow');
    if (a)
        a.classList.toggle('go', !!bg);
    if (b)
        b.classList.toggle('go', yes(nt.notify));
    if (now)
        now.textContent = yes(S.info.service) ? t('SET_BG_NOW_ON') : bg ? t('SET_BG_NEXT') : '';
}
// ---------- строка состояния и опрос ----------
function renderBar() {
    if (miniOn)
        return;
    const n = S.node, m = S.miner;
    if (WEB) {
        const soon = !yes(S.info.launched);
        $('bar').innerHTML = `<span class="net${isMain() ? ' main' : ''}">${esc(netName())}</span><span><span class="dot" style="background:var(--${soon ? 'ac' : n.ok ? 'ok' : 'bad'})"></span>${t(soon ? 'BAR_NOT_LAUNCHED' : n.ok ? 'WEB_ONLINE' : 'WEB_OFFLINE')}</span>${soon ? '' : `<span>${t('BAR_HEIGHT')} <b>${esc(n.height ?? '…')}</b></span>`}`;
        return;
    }
    const sync = n.ok && !yes(S.info.launched) ? ['var(--ac)', t('BAR_NOT_LAUNCHED')] : !n.ok ? ['var(--bad)', t('BAR_NODE_DOWN')] : n.syncing === true || n.syncing === 'true' ? ['var(--ac)', t('BAR_SYNCING')] : ['var(--ok)', t('BAR_SYNCED')];
    $('bar').innerHTML = `<span class="net${isMain() ? ' main' : ''}">${esc(netName())}</span>
   <span><span class="dot" style="background:${sync[0]}"></span>${sync[1]}</span>
   <span>${t('BAR_HEIGHT')} <b>${esc(n.height ?? '…')}</b></span><span>${t('BAR_PEERS', esc(n.peers ?? '…'))}</span><span>${t('BAR_KEEPERS', esc(n.nodes ?? '…'))}</span>
   <span>${isOn(m) ? `<span class="ac link" id="barmine">${t('BAR_MINING', Number(m.hashrate || 0).toLocaleString(lang()))}</span>` : t('BAR_MINING_OFF')}</span>${n.update ? `<span class="bad">${n.update === 'locked_in' ? t('BAR_UPDATE_SOON', Math.max(0, Number(n.update_at) - Number(n.height))) : t('BAR_UPDATE_VOTING')}</span>` : ''}`;
    const bm = document.getElementById('barmine');
    if (bm)
        bm.onclick = () => go('mining');
}
let polling = false;
async function poll() {
    if (polling)
        return;
    polling = true;
    try {
        [S.node, S.miner] = await Promise.all([call('node', 'status'), call('miner', 'stats')]);
        if (S.address && !S.sending) {
            S.balance = await call('wallet', 'balance');
            if (S.balance.ok && nonzero(S.balance.just_matured))
                toast(t('JUST_MATURED', nice(S.balance.just_matured_nxc)));
            const sub = document.querySelector('#bal .hsub'), was = document.getElementById('balnum');
            if (S.balance.ok && sub && was)
                sub.innerHTML = heroSub();
            else {
                const el = document.getElementById('bal');
                if (el)
                    el.innerHTML = heroAmount();
            }
            renderMini();
            // Запросы на подпись: на своём экране — сразу, иначе раз в 15 с — для метки в меню.
            if (S.balance.ok && (S.page === 'vault' || Date.now() - vaultAt > 15000))
                await loadVaults();
            if (S.page === 'wallet' && S.balance.ok && Number(S.balance.height) !== Number(S.histHeight))
                loadRecent();
        }
        renderBar();
    }
    finally {
        polling = false;
    }
}
document.addEventListener('keydown', e => { if (e.key === 'Escape')
    closeModal(); });
document.addEventListener('click', e => { const p = $('pop'); if (p.innerHTML && !e.target.closest('.pop, #me'))
    p.innerHTML = ''; });
const MINI = new URLSearchParams(location.search).get('mini');
const IS_MINI = !!MINI;
loadLang(localStorage.getItem('lang') || '').then(() => {
    if (MINI === 'node')
        return startMiniNode();
    if (IS_MINI)
        return startMini();
    renderNav();
    start();
    if (WEB) {
        window.addEventListener('popstate', onRoute);
        loadWebMine();
        window.setInterval(loadWebMine, 600000);
        window.setInterval(loadGift, 60000);
        window.setInterval(() => { if (S.page === 'raffle' || S.page === 'wallet')
            loadRaffle(); }, 15000);
    }
    // Вернулись из мини-окна — сразу свежие показатели.
    window.addEventListener('focus', () => { if (S.address && !S.sending) {
        poll();
        if (S.page === 'mining')
            refreshMining();
    } });
});
export {};
