#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
case "${PLATFORM_NAME:?Xcode sets it for the platform it builds}" in
  iphoneos) TARGET=aarch64-apple-ios ;;
  iphonesimulator) TARGET=aarch64-apple-ios-sim ;;
  macosx) TARGET=aarch64-apple-darwin ;;
esac
case "${CONFIGURATION:-Debug}" in
  Release) PROFILE=release OUT=release ;;
  *) PROFILE=dev OUT=debug ;;
esac
cargo_outside_xcode() {
  env -i HOME="$HOME" PATH="$HOME/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" IPHONEOS_DEPLOYMENT_TARGET=26.0 MACOSX_DEPLOYMENT_TARGET=26.0 cargo "$@"
}
put() {
  mkdir -p "$(dirname "$2")"
  cmp -s "$1" "$2" || cp "$1" "$2"
}
cargo_outside_xcode build -p molf-mobile --target $TARGET --profile $PROFILE
cargo_outside_xcode build -p molf-mobile
FRESH=$(mktemp -d)
trap 'rm -rf "$FRESH"' EXIT
cargo_outside_xcode run -q -p molf-mobile --features cli --bin uniffi-bindgen -- generate --library target/debug/libmolf_mobile.dylib --language swift --out-dir "$FRESH"
put "$FRESH/molf_mobile.swift" apple/Shared/Bindings/molf_mobile.swift
put "$FRESH/molf_mobileFFI.h" apple/build/headers/molf_mobileFFI.h
put "$FRESH/molf_mobileFFI.modulemap" apple/build/headers/module.modulemap
put target/$TARGET/$OUT/libmolf_mobile.a apple/build/$PLATFORM_NAME/libmolf_mobile.a
