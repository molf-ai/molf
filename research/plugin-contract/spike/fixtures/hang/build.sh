#!/usr/bin/env sh
set -e
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/molf_fixture_hang.wasm hang.wasm
