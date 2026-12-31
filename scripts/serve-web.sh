#!/usr/bin/env bash
# Serves the built WASM web app locally with COOP/COEP headers for SharedArrayBuffer.
#
# Usage:
#   ./scripts/serve-web.sh [port]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
dir="$ROOT/bin/web_rune"
port="${1:-8001}"

if [ ! -f "$dir/serve.py" ]; then
    echo "error: $dir is not built yet. Run ./scripts/build-web.sh first." >&2
    exit 1
fi

exec python3 "$dir/serve.py" "$port"
