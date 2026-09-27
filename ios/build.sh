#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
PHONE="iPhone 17"
MODE=${1:-sim}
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
    xcodebuild -project ios/molf-ios.xcodeproj -scheme molf-ios -destination 'generic/platform=iOS' -derivedDataPath ios/build/device -quiet build DEVELOPMENT_TEAM=$TEAM CODE_SIGN_STYLE=Automatic -allowProvisioningUpdates
    xcrun devicectl device install app --device "$UDID" ios/build/device/Build/Products/Debug-iphoneos/molf-ios.app
    ;;
esac
