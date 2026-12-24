#!/usr/bin/env bash
# Builds the multithreaded WASM web apps (gpui and/or rune) into bin/web_*.
#
# Usage:
#   ./scripts/build-web.sh {gpui|rune|all}
#
# Optional environment variables:
#   PROFILE=dist|release|dev   Cargo profile (default: dist)
#   JOBS=1                     Cargo build jobs (default: 1)
#   TOOLCHAIN=nightly          Rustup toolchain for -Z build-std (default: nightly)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

PROFILE="${PROFILE:-dist}"
JOBS="${JOBS:-1}"
TOOLCHAIN="${TOOLCHAIN:-nightly}"

if [ "$PROFILE" = "dev" ]; then
    OUT_PROFILE="debug"
else
    OUT_PROFILE="$PROFILE"
fi

WASM_OPT_FLAGS=(
    -O3
    --enable-threads
    --enable-bulk-memory
    --enable-mutable-globals
    --enable-sign-ext
    --enable-nontrapping-float-to-int
    --enable-simd
    --strip-debug
    --strip-producers
)

optimize_and_package() {
    local name="$1"
    local wasm_in="$2"
    local web_src="$3"
    local out_dir="$4"

    rm -rf "$out_dir"
    mkdir -p "$out_dir"

    wasm-bindgen \
        --target web \
        --no-typescript \
        --out-dir "$out_dir" \
        --out-name "$name" \
        "$wasm_in"

    local wasm_out="$out_dir/${name}_bg.wasm"
    if [ "$OUT_PROFILE" != "debug" ]; then
        if command -v wasm-opt >/dev/null 2>&1; then
            echo "==> wasm-opt (${name})"
            wasm-opt "${WASM_OPT_FLAGS[@]}" "$wasm_out" -o "$wasm_out"
        else
            echo "note: wasm-opt not found, skipping post-optimization (install 'binaryen' to enable)" >&2
        fi
    fi

    cp "$web_src/index.html" "$web_src/serve.py" "$out_dir/"

    local size
    size=$(stat -c %s "$wasm_out")
    sed -i -E "s/(name=\"wasm-bytes\" content=\")[0-9]+(\")/\1${size}\2/" "$out_dir/index.html"

    echo "==> ${name}: ${out_dir} ($(numfmt --to=iec-i --suffix=B "$size" 2>/dev/null || echo "${size} bytes"))"
}

build_gpui() {
    echo "==> Building string_art_app (wasm, profile=${PROFILE}, jobs=${JOBS})"
    cargo "+$TOOLCHAIN" web --profile "$PROFILE" -j "$JOBS"
    optimize_and_package \
        "string_art_app" \
        "$ROOT/target/wasm32-unknown-unknown/${OUT_PROFILE}/string_art_app.wasm" \
        "$ROOT/string_art_app/web" \
        "$ROOT/bin/web_gpui"
}

build_rune() {
    echo "==> Building string_art_app_rune (wasm, profile=${PROFILE}, jobs=${JOBS})"
    (cd "$ROOT/string_art_app_rune" && cargo "+$TOOLCHAIN" web --profile "$PROFILE" -j "$JOBS")
    optimize_and_package \
        "string_art_app_rune" \
        "$ROOT/string_art_app_rune/target/wasm32-unknown-unknown/${OUT_PROFILE}/string_art_app_rune.wasm" \
        "$ROOT/string_art_app_rune/web" \
        "$ROOT/bin/web_rune"
}

case "${1:-all}" in
gpui)
    build_gpui
    ;;
rune)
    build_rune
    ;;
all)
    build_gpui
    build_rune
    ;;
*)
    echo "usage: $0 {gpui|rune|all}" >&2
    exit 2
    ;;
esac
