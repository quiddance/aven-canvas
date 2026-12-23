#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
bindgen=${WASM_BINDGEN:-target/wasm-tools/bin/wasm-bindgen}
if [ ! -x "$bindgen" ]; then bindgen=wasm-bindgen; fi

cargo test --locked --manifest-path native/Cargo.toml --target-dir target page_compatibility
cargo build --locked -p canvas-render --lib --features page-replay --target wasm32-unknown-unknown --target-dir target
"$bindgen" --target nodejs --out-dir target/page-tests --out-name pages \
    target/wasm32-unknown-unknown/debug/canvas_render.wasm
node render/verify-pages.mjs
