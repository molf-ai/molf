#!/usr/bin/env bash
set -euo pipefail
lab_root="$(cd "$(dirname "$0")/.." && pwd)"
if [ "$(uname -s)" != Darwin ]; then echo 'Run this script on macOS.' >&2; exit 1; fi
export DEVELOPER_DIR="${DEVELOPER_DIR:-$(xcode-select -p)}"
export SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"
export MACOSX_DEPLOYMENT_TARGET=13.0
export RUSTUP_TOOLCHAIN=1.95.0
export CC="$(xcrun --find clang)"
export CXX="$(xcrun --find clang++)"
export GHOSTTY_VT_LIB_DIR="$lab_root/spike/vt-out/lib"
rustup target add --toolchain 1.95.0 wasm32-wasip2
if [ ! -f "$GHOSTTY_VT_LIB_DIR/libghostty-vt.a" ]; then
    VT_OUT="$lab_root/spike/vt-out" bash "$lab_root/../terminal-engine/spike/build_vt.sh"
fi
bash "$lab_root/scripts/build.sh"
