#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release -p canvas-render --features native-bench --bin native
sh render/build-web.sh
node render/package.mjs
