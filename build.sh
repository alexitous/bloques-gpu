#!/bin/sh
# Compila a WebAssembly y genera el envoltorio JS en web/pkg
set -e
cd "$(dirname "$0")"
cargo build --release --target wasm32-unknown-unknown
wasm-bindgen --target web --no-typescript --out-dir web/pkg target/wasm32-unknown-unknown/release/bloques_gpu.wasm
ls -l web/pkg
