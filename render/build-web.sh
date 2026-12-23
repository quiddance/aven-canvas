#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
bindgen=${WASM_BINDGEN:-target/wasm-tools/bin/wasm-bindgen}
if [ ! -x "$bindgen" ]; then bindgen=wasm-bindgen; fi
RUSTFLAGS="-Ctarget-feature=+simd128" cargo build --locked --release -p canvas-render --lib --target wasm32-unknown-unknown
"$bindgen" --target web --out-dir target/renderer-web target/wasm32-unknown-unknown/release/canvas_render.wasm
