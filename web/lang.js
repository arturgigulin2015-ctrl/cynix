// Язык сайтов блоков и майнинга (J-149): тексты в locales/<код>.json, реестр общий с окном программы.
// Основной — английский (США); выбор человека запоминает браузер.
window.CYNIX_LANG = async (section, wanted, changed) => {
  const V = new URL(document.querySelector('script[src*="lang.js"]').src).search, json = f => fetch(`locales/${f}.json${V}`).then(r => r.json());
  const reg = await json('languages'), known = c => reg.languages.some(l => l.code === c);
  const saved = localStorage.getItem('lang'), box = document.getElementById('lang');
  let code = [wanted, saved, reg.default_locale].find(known), all = await json(code);
  const L = {
    get code() { return code; },
    /** Текст с подстановками {0}, {1}…; число первым — для форм слова («1 блок», «2 блока»). */
    f(text, ...a) {
      if (typeof text === 'object') text = text[new Intl.PluralRules(code).select(a[0])] ?? text.other;
      return text.replace(/\{(\d)\}/g, (_, i) => a[i]);
    },
    get t() { return all[section]; },
    get kinds() { return all.kinds; },
  };
  for (const l of reg.languages) box.add(new Option(l.native_name, l.code, false, l.code === code));
  box.onchange = async () => {
    const next = await json(box.value).catch(() => null); if (!next) { box.value = code; return; }
    all = next; code = box.value; localStorage.setItem('lang', code); document.documentElement.lang = code; changed();
  };
  document.documentElement.lang = code;
  return L;
};
