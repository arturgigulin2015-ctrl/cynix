#!/usr/bin/env bash
# Сборка Cynix для linux-x64 → zip в папке клона cynix-releases. Пример: ./scripts/build-linux-x64.sh ~/cynix-releases
exec "$(dirname "$0")/release.sh" "${1:?папка клона cynix-releases}" linux-x64
