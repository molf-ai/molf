#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
TOOLS="$HOME/.nix-profile/bin:/run/current-system/sw/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
env -i HOME="$HOME" PATH="$TOOLS" vendor/fetch-ghostty.sh >/dev/null
if ! xcrun metal -v >/dev/null 2>&1; then
  echo "error: GhosttyKit needs Xcode's Metal Toolchain: xcodebuild -downloadComponent MetalToolchain" >&2
  exit 1
fi
if ! env -i PATH="$TOOLS" sh -c 'command -v zig' >/dev/null; then
  echo "error: GhosttyKit needs zig 0.16 on PATH (nix develop, or brew install zig)" >&2
  exit 1
fi
(cd vendor/ghostty && env -i HOME="$HOME" PATH="$TOOLS" zig build \
  -Demit-xcframework=true -Dxcframework-target=native -Demit-macos-app=false -Doptimize=ReleaseFast \
  --cache-dir ../../target/zig-cache/local --global-cache-dir ../../target/zig-cache/global)
BUILT=vendor/ghostty/macos/GhosttyKit.xcframework
PLACED=apple/build/GhosttyKit.xcframework
cmp -s "$BUILT/macos-arm64/libghostty-internal.a" "$PLACED/macos-arm64/libghostty-internal.a" \
  && cmp -s "$BUILT/macos-arm64/Headers/ghostty.h" "$PLACED/macos-arm64/Headers/ghostty.h" && exit 0
rm -rf "$PLACED"
mkdir -p apple/build
ditto "$BUILT" "$PLACED"
