#!/usr/bin/env bash
# Serves a built WASM web app locally with COOP/COEP headers for SharedArrayBuffer.
#
# Usage:
#   ./scripts/serve-web.sh {gpui|rune} [port]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

app="${1:-}"
case "$app" in
gpui)
    dir="$ROOT/bin/web_gpui"
    default_port=8000
    ;;
rune)
    dir="$ROOT/bin/web_rune"
    default_port=8001
    ;;
*)
    echo "usage: $0 {gpui|rune} [port]" >&2
    exit 2
    ;;
esac

port="${2:-$default_port}"

if [ ! -f "$dir/serve.py" ]; then
    echo "error: $dir is not built yet. Run ./scripts/build-web.sh $app first." >&2
    exit 1
fi

exec python3 "$dir/serve.py" "$port"
