#!/usr/bin/env bash
set -euo pipefail
lab_root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$lab_root/plugins/dist"
cargo build --locked --offline --release --manifest-path "$lab_root/plugins/Cargo.toml" --target wasm32-wasip2
cp "$lab_root/plugins/target/wasm32-wasip2/release/molf_lab_plugin.wasm" "$lab_root/plugins/dist/git.wasm"
cargo build --locked --offline --release --manifest-path "$lab_root/plugins/Cargo.toml" --no-default-features --features runbook --target wasm32-wasip2
cp "$lab_root/plugins/target/wasm32-wasip2/release/molf_lab_plugin.wasm" "$lab_root/plugins/dist/runbook.wasm"
cargo build --locked --offline --release --manifest-path "$lab_root/spike/Cargo.toml" -p molf-window -p molf-client -j 4
