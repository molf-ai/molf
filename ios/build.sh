#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
export IPHONEOS_DEPLOYMENT_TARGET=26.0
SIM=aarch64-apple-ios-sim
DEVICE=aarch64-apple-ios
PHONE="iPhone 17"
MODE=${1:-sim}
cargo build -p molf-mobile --target $SIM
cargo run -q -p molf-mobile --features cli --bin uniffi-bindgen -- generate --library target/debug/libmolf_mobile.dylib --language swift --out-dir ios/App/Bindings
mkdir -p ios/build/headers ios/build/iphonesimulator
cp ios/App/Bindings/molf_mobileFFI.h ios/build/headers/
cp ios/App/Bindings/molf_mobileFFI.modulemap ios/build/headers/module.modulemap
cp target/$SIM/debug/libmolf_mobile.a ios/build/iphonesimulator/libmolf_mobile.a
(cd ios && xcodegen --quiet -s project.yml)
simulator() {
  xcodebuild -project ios/molf-ios.xcodeproj -scheme molf-ios -destination "platform=iOS Simulator,name=$PHONE" -derivedDataPath ios/build/derived -quiet "$@"
}
case "$MODE" in
  sim)
    simulator build
    xcrun simctl boot "$PHONE" 2>/dev/null || true
    xcrun simctl install "$PHONE" ios/build/derived/Build/Products/Debug-iphonesimulator/molf-ios.app
    xcrun simctl launch "$PHONE" su.molf.ios
    ;;
  test)
    simulator test -only-testing:molf-iosTests
    ;;
  for-testing)
    simulator build-for-testing
    ;;
  device)
    UDID=${2:?device UDID from `xcrun devicectl list devices`}
    TEAM=${DEVELOPMENT_TEAM:?Personal Team id from Xcode Settings - Accounts}
    cargo build -p molf-mobile --target $DEVICE
    mkdir -p ios/build/iphoneos
    cp target/$DEVICE/debug/libmolf_mobile.a ios/build/iphoneos/libmolf_mobile.a
    xcodebuild -project ios/molf-ios.xcodeproj -scheme molf-ios -destination 'generic/platform=iOS' -derivedDataPath ios/build/device -quiet build DEVELOPMENT_TEAM=$TEAM CODE_SIGN_STYLE=Automatic -allowProvisioningUpdates
    xcrun devicectl device install app --device "$UDID" ios/build/device/Build/Products/Debug-iphoneos/molf-ios.app
    ;;
esac
