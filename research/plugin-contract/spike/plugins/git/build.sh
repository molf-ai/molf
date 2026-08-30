#!/usr/bin/env sh
# Build the plugin. Separate from the host and for a different target —
# otherwise "plugins are installed from outside" would stay a claim.
set -e
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/molf_plugin_git.wasm plugin.wasm
ls -l plugin.wasm
