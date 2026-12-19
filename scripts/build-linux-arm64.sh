#!/usr/bin/env bash
# Сборка Cynix для linux-arm64 → zip в папке клона cynix-releases. Пример: ./scripts/build-linux-arm64.sh ~/cynix-releases
exec "$(dirname "$0")/release.sh" "${1:?папка клона cynix-releases}" linux-arm64
