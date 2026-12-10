#!/usr/bin/env bash
# Runs kaspar98/StringArt (--rgb) over the example images of this repository,
# with parameters close to string_art/examples/multicolor_image.rs, to compare
# its output with ours.
#
#   ./python/run.sh            # every image
#   ./python/run.sh tiger.jpg  # only the images given (names in examples/assets)
#
# Everything it creates stays in this folder: kaspar_StringArt/ (the clone),
# venv/ and out/ (the results).
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ASSETS="$HERE/../string_art/examples/assets"
CLONE="$HERE/kaspar_StringArt"
VENV="$HERE/venv"
OUT="$HERE/out"

# Equivalent to multicolor_image.rs:
#   SIZE=600, NAILS=512, THREADS=12000 (4000 per channel, since each of the
#   R, G and B runs has its own pulls).
SIZE=600
NAIL_STEP=2     # on its 300px circle, step 2 gives roughly 400-450 nails
PULLS=4000      # per channel
# The optimization assumes 0.1 per pull on a 300px canvas. A 1px line covers half
# the area fraction at 600px, so the same tone needs double: 0.2.
STRENGTH=0.2

if [ ! -d "$CLONE/.git" ]; then
    git clone --depth 1 https://github.com/kaspar98/StringArt "$CLONE"
fi

if [ ! -x "$VENV/bin/python" ]; then
    python3 -m venv "$VENV"
    "$VENV/bin/pip" install --quiet numpy scikit-image matplotlib
fi

mkdir -p "$OUT"

if [ "$#" -gt 0 ]; then
    IMAGES=("$@")
else
    IMAGES=(tiger.jpg lion.png)
fi

for name in "${IMAGES[@]}"; do
    input="$ASSETS/$name"
    output="$OUT/${name%.*}_rgb.png"
    echo "== $name -> $output"
    # -I: do not import anything from the current folder or the script's one.
    (cd "$OUT" && time "$VENV/bin/python" -I "$CLONE/generate.py" \
        -i "$input" -o "$output" \
        --rgb -d "$SIZE" -n "$NAIL_STEP" -l "$PULLS" -s "$STRENGTH")
done

echo "Done. Results in $OUT"
