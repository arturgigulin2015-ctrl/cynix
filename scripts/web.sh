#!/usr/bin/env bash
# Собрать сайты: кошелёк target/web/wallet (J-140), блоки target/web/blocks (J-141), майнинг target/web/mine (J-142) — docs/WEB.md.
#   ./scripts/web.sh                  — для проверки у себя (шлюз раздаёт и страницу)
#   ./scripts/web.sh https://шлюз/    — для GitHub, со ссылками сайтов друг на друга
#   ./scripts/web.sh https://шлюз/ main — две сети, основная первой (J-152): её шлюз — https://шлюз/main/, страница майнинга — target/web/mine-main
#   ./scripts/web.sh https://шлюз/ early — до запуска (J-154): как без аргумента, но основной кошелёк уже можно открыть
#   ./scripts/web.sh https://шлюз/ auto — до запуска, но в час запуска сайты сами переключаются на основную сеть (J-162)
set -euo pipefail
cd "$(dirname "$0")/.."
GATE="${1:-}"; NET=testnet; NETS="{ testnet: '$GATE' }"
if [ "${2:-}" = main ]; then NET=mainnet; NETS="{ mainnet: '${GATE}main/', testnet: '$GATE' }"; fi
LAUNCH=0; [[ "${2:-}" != early && "${2:-}" != auto ]] || { LAUNCH=1798804800; NETS="{ testnet: '$GATE', mainnet: '${GATE}main/' }"; } # 01.01.2027 12:00 UTC, дата объявлена
[ "${2:-}" != auto ] || export CYNIX_LAUNCH=$LAUNCH # дата для кошелька в браузере
WALLET="${GATE:+https://cynix-crypto.github.io/}"; BLOCKS="${GATE:+https://cynix-block.github.io/}"
UI=crates/cynix-app/ui; W=target/web/wallet; B=target/web/blocks; M=target/web/mine
# Майнинг — только с нашего сервера (правила GitHub Pages его запрещают): `mine/` у шлюза каждой сети.
# Файл публичный: без путей этого компьютера внутри (заменяет rustflags из .cargo/config.toml).
RUSTFLAGS="--cfg getrandom_backend=\"wasm_js\" --remap-path-prefix=$PWD=nxc --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo --remap-path-prefix=$(rustc --print sysroot)=rust" \
  cargo build --release -q -p nxc-web-wallet -p nxc-web-miner --target wasm32-unknown-unknown
(cd crates/cynix-app && npm run -s build)
rm -rf "$W" "$B" "$M"; mkdir -p "$W" "$B" "$M"
wasm-bindgen --target no-modules --no-typescript --out-name wallet --out-dir "$W" target/wasm32-unknown-unknown/release/nxc_web_wallet.wasm
wasm-bindgen --target no-modules --no-typescript --out-name miner --out-dir "$M" target/wasm32-unknown-unknown/release/nxc_web_miner.wasm
cp -r "$UI"/{app.js,style.css,locales,vendor} "$W/"
cp -r web/wallet/* "$W/"; cp web/blocks/* "$B/"; cp web/mine/* web/blocks/style.css "$M/"
for d in "$B" "$M"; do cp web/lang.js "$d/"; mkdir -p "$d/locales"; cp web/locales/*.json "$UI/locales/languages.json" "$d/locales/"; done
rm "$W/locales/README.md"
echo "window.CYNIX_WEB = { net: '$NET', nets: $NETS, launch: $LAUNCH, blocks: '$BLOCKS' };" > "$W/config.js"
echo "window.CYNIX_BLOCKS = { net: '$NET', nets: $([ "$LAUNCH" = 0 ] && echo "$NETS" || echo "{ testnet: '$GATE' }"), wallet: '$WALLET' };" > "$B/config.js"
if [ -n "${CYNIX_LAUNCH:-}" ]; then
  # Решают часы посетителя: до часа запуска — как `early`, после — как `main`.
  echo "if (Date.now() >= ${LAUNCH}000) { CYNIX_WEB.net = 'mainnet'; CYNIX_WEB.launch = 0; }" >> "$W/config.js"
  echo "if (Date.now() >= ${LAUNCH}000) { CYNIX_BLOCKS.net = 'mainnet'; CYNIX_BLOCKS.nets = { mainnet: '${GATE}main/', testnet: '$GATE' }; }" >> "$B/config.js"
fi
MS=("$M"); [ "$NET" = testnet ] || { rm -rf "$M-main"; cp -r "$M" "$M-main"; MS+=("$M-main"); }
for d in "${MS[@]}"; do
  n=testnet; q=; [ "$NET" = testnet ] || q="?net=testnet"; [ "$d" = "$M" ] || { n=mainnet; q=; }
  echo "window.CYNIX_MINE = { net: '$n', blocks: '${BLOCKS:+$BLOCKS$q}', wallet: '$WALLET' };" > "$d/config.js"
done
for d in "$W" "$B" "${MS[@]}"; do
  cp assets/icons/cynix-dark.png "$d/logo.png"
  sed -i "s| __GATEWAY__|${GATE:+ $GATE}|" "$d/index.html"
  # GitHub разрешает браузеру 10 минут не спрашивать о новом: номер сборки в адресе файла заставляет взять свежий.
  V=$(find "$d" -type f -print0 | sort -z | xargs -0 cat | sha256sum | cut -c1-10)
  sed -i -E "s#(src|href)=\"([A-Za-z/]+\.(js|css))\"#\1=\"\2?v=$V\"#g" "$d/index.html"
done
[ -n "$GATE" ] || cp -r "$M" "$W/mine" # у себя всё раздаёт один шлюз
du -sh "$W" "$B" "${MS[@]}"
./scripts/clean_target.sh
