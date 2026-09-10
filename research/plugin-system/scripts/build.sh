#!/usr/bin/env bash
set -euo pipefail
lab_root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$lab_root/plugins/dist"
cargo_flags=(--locked)
if [ "${MOLF_OFFLINE:-0}" = 1 ]; then cargo_flags+=(--offline); fi
cargo build "${cargo_flags[@]}" --release --manifest-path "$lab_root/plugins/Cargo.toml" --target wasm32-wasip2
cp "$lab_root/plugins/target/wasm32-wasip2/release/molf_lab_plugin.wasm" "$lab_root/plugins/dist/git.wasm"
cargo build "${cargo_flags[@]}" --release --manifest-path "$lab_root/plugins/Cargo.toml" --no-default-features --features runbook --target wasm32-wasip2
cp "$lab_root/plugins/target/wasm32-wasip2/release/molf_lab_plugin.wasm" "$lab_root/plugins/dist/runbook.wasm"
cargo build "${cargo_flags[@]}" --release --manifest-path "$lab_root/spike/Cargo.toml" -p molf-window -p molf-client -j "${MOLF_BUILD_JOBS:-2}"
