#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --release --locked -p canvas-replay --bin canvas-replay
cargo build --release --locked --target wasm32-unknown-unknown -p canvas-replay --lib
node verify.mjs "$@"
