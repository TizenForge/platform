#!/usr/bin/env bash
set -euo pipefail
out=$(realpath "$1")
cd "$(dirname "$0")"
cp config.xml index.html gl.js "$out"
clang --target=wasm32 -O3 -nostdlib -c layout.c -o "$out/layout.o"
cd "$out"
"$(rustc --print sysroot)/lib/rustlib/$(rustc -vV|sed -n 's/^host: //p')/bin/rust-lld" -flavor wasm --no-entry --export=layout --export-memory layout.o -o layout.wasm
for mode in js wasm gl-js gl-wasm; do
    echo "const mode='$mode';" >mode.js
    if [[ $mode == *wasm ]]; then echo "const binary='$(base64 -w0 layout.wasm)';" >>mode.js; fi
    if [[ $mode == gl-* ]]; then cat gl.js >>mode.js; fi
    zip -q "$mode.wgt" config.xml index.html mode.js
done
