#!/usr/bin/env bash
# Сборка Cynix для windows → zip в папке клона cynix-releases. Пример: ./scripts/build-windows.sh ~/cynix-releases
exec "$(dirname "$0")/release.sh" "${1:-dist}" windows
