#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
SIM=aarch64-apple-ios-sim
cargo build -p molf-mobile --target $SIM
cargo run -q -p molf-mobile --features cli --bin uniffi-bindgen -- generate --library target/debug/libmolf_mobile.dylib --language swift --out-dir ios/App/Bindings
mkdir -p ios/build/headers
cp target/$SIM/debug/libmolf_mobile.a ios/build/
cp ios/App/Bindings/molf_mobileFFI.h ios/build/headers/
cp ios/App/Bindings/molf_mobileFFI.modulemap ios/build/headers/module.modulemap
rm -rf ios/build/molf_mobile.xcframework
xcodebuild -create-xcframework -library ios/build/libmolf_mobile.a -headers ios/build/headers -output ios/build/molf_mobile.xcframework
(cd ios && xcodegen -s project.yml)
xcodebuild -project ios/molf-ios.xcodeproj -scheme molf-ios -destination 'platform=iOS Simulator,name=iPhone 17' -derivedDataPath ios/build/derived -quiet build
xcrun simctl boot "iPhone 17" 2>/dev/null || true
xcrun simctl install "iPhone 17" ios/build/derived/Build/Products/Debug-iphonesimulator/molf-ios.app
xcrun simctl launch "iPhone 17" su.molf.ios
