#!/usr/bin/env bash
# Run from the firmware directory with PlatformIO installed.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${FAMILIAR_PORT:?Set FAMILIAR_PORT to the board stable USB serial path}"
if [[ ! -c "$FAMILIAR_PORT" ]]; then
    echo 'Board unavailable' >&2
    exit 1
fi
pio run -e cores3 -t upload --upload-port "$FAMILIAR_PORT" -j 4
