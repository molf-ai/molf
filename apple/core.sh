#!/bin/sh
# The phone's core (crates/molf-mobile) for the platform Xcode builds: a
# static archive, and its Swift bindings generated from the host's build of
# the same crate. Run by the flof-core target before the app compiles.
set -eu
cd "$(dirname "$0")/.."
case "${PLATFORM_NAME:?Xcode sets it for the platform it builds}" in
  iphoneos) TARGET=aarch64-apple-ios ;;
  iphonesimulator) TARGET=aarch64-apple-ios-sim ;;
  *) echo "core.sh: no Rust target for $PLATFORM_NAME" >&2; exit 1 ;;
esac
case "${CONFIGURATION:-Debug}" in
  Release) PROFILE=release OUT=release ;;
  *) PROFILE=dev OUT=debug ;;
esac
# Xcode's environment points cargo's linker and SDK at the app's platform;
# the host build of the bindings generator would pick them up.
cargo_outside_xcode() {
  env -i HOME="$HOME" PATH="$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin" \
    IPHONEOS_DEPLOYMENT_TARGET=26.0 cargo "$@"
}
put() {
  mkdir -p "$(dirname "$2")"
  cmp -s "$1" "$2" || cp "$1" "$2"
}
# A static archive only for the app: the crate itself stays cdylib + rlib,
# which Android and the tests want, so the archive is asked of rustc here.
cargo_outside_xcode rustc -p molf-mobile --lib --crate-type staticlib --target $TARGET --profile $PROFILE
cargo_outside_xcode build -p molf-mobile
FRESH=$(mktemp -d)
trap 'rm -rf "$FRESH"' EXIT
cargo_outside_xcode run -q -p molf-mobile --features cli --bin uniffi-bindgen -- generate \
  --library target/debug/libmolf_mobile.dylib --language swift --out-dir "$FRESH"
put "$FRESH/molf_mobile.swift" apple/Shared/Bindings/molf_mobile.swift
put "$FRESH/molf_mobileFFI.h" apple/build/headers/molf_mobileFFI.h
put "$FRESH/molf_mobileFFI.modulemap" apple/build/headers/module.modulemap
put target/$TARGET/$OUT/libmolf_mobile.a apple/build/$PLATFORM_NAME/libmolf_mobile.a
