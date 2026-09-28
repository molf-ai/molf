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
    xcrun simctl install "$PHONE" ios/build/derived/Build/Products/Debug-iphonesimulator/molf.app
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
    xcodebuild -project ios/molf-ios.xcodeproj -scheme molf-ios -configuration Release -destination "id=$UDID" -derivedDataPath ios/build/device -allowProvisioningUpdates -quiet build
    xcrun devicectl device install app --device "$UDID" ios/build/device/Build/Products/Release-iphoneos/molf.app
    xcrun devicectl device process launch --device "$UDID" su.molf.ios
    ;;
esac
