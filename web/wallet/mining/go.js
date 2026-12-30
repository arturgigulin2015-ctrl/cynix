// Короткий адрес страницы майнинга: /mining/ ведёт на шлюз нужной сети. Адрес кошелька — после «#», на GitHub он не уходит.
const C = window.CYNIX_WEB, asked = new URLSearchParams(location.search).get('net');
const net = Object.hasOwn(C.nets, asked) ? asked : C.net;
const to = new URL(C.nets[net] + 'mine/', new URL('..', location.href)).href + location.hash;
document.getElementById('go').href = to;
location.replace(to);
