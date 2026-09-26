#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
SIM=aarch64-apple-ios-sim
DEVICE=aarch64-apple-ios
MODE=${1:-sim}
cargo build -p molf-mobile --target $SIM
cargo run -q -p molf-mobile --features cli --bin uniffi-bindgen -- generate --library target/debug/libmolf_mobile.dylib --language swift --out-dir ios/App/Bindings
mkdir -p ios/build/headers
cp ios/App/Bindings/molf_mobileFFI.h ios/build/headers/
cp ios/App/Bindings/molf_mobileFFI.modulemap ios/build/headers/module.modulemap
cp target/$SIM/debug/libmolf_mobile.a ios/build/libmolf_mobile-sim.a
(cd ios && xcodegen -s project.yml)
if [ "$MODE" = sim ]; then
  rm -rf ios/build/molf_mobile.xcframework
  xcodebuild -create-xcframework -library ios/build/libmolf_mobile-sim.a -headers ios/build/headers -output ios/build/molf_mobile.xcframework
  xcodebuild -project ios/molf-ios.xcodeproj -scheme molf-ios -destination 'platform=iOS Simulator,name=iPhone 17' -derivedDataPath ios/build/derived -quiet build
  xcrun simctl boot "iPhone 17" 2>/dev/null || true
  xcrun simctl install "iPhone 17" ios/build/derived/Build/Products/Debug-iphonesimulator/molf-ios.app
  xcrun simctl launch "iPhone 17" su.molf.ios
elif [ "$MODE" = device ]; then
  UDID=${2:?device UDID from `xcrun devicectl list devices`}
  TEAM=${DEVELOPMENT_TEAM:?Personal Team id from Xcode Settings - Accounts}
  cargo build -p molf-mobile --target $DEVICE
  cp target/$DEVICE/debug/libmolf_mobile.a ios/build/libmolf_mobile-device.a
  rm -rf ios/build/molf_mobile.xcframework
  xcodebuild -create-xcframework -library ios/build/libmolf_mobile-sim.a -headers ios/build/headers -library ios/build/libmolf_mobile-device.a -output ios/build/molf_mobile.xcframework
  xcodebuild -project ios/molf-ios.xcodeproj -scheme molf-ios -destination 'generic/platform=iOS' -derivedDataPath ios/build/device -quiet build DEVELOPMENT_TEAM=$TEAM CODE_SIGN_STYLE=Automatic -allowProvisioningUpdates
  xcrun devicectl device install app --device $UDID ios/build/device/Build/Products/Debug-iphoneos/molf-ios.app
fi
