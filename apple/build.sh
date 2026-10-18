#!/bin/sh
# flof for iPhone from the command line.
#   ./apple/build.sh                       the simulator: build, install, launch
#   ./apple/build.sh device <udid> <team>  a phone on the cable: a release build
#                                          signed by <team>, installed, launched
# `xcrun devicectl list devices` names the phone's UDID; the team is the
# ten-character id Xcode shows for the Apple ID under Settings › Accounts.
set -eu
cd "$(dirname "$0")/.."
PHONE="${PHONE:-iPhone 17}"
MODE=${1:-sim}
(cd apple && xcodegen --quiet -s project.yml)
case "$MODE" in
  sim)
    xcodebuild -project apple/flof.xcodeproj -scheme flof -destination "platform=iOS Simulator,name=$PHONE" \
      -derivedDataPath apple/build/derived -quiet build
    xcrun simctl boot "$PHONE" 2>/dev/null || true
    xcrun simctl install "$PHONE" apple/build/derived/Build/Products/Debug-iphonesimulator/flof.app
    xcrun simctl launch "$PHONE" dev.flof.ios
    ;;
  device)
    UDID=${2:?device UDID from xcrun devicectl list devices}
    TEAM=${3:?team id of your Apple ID, from Xcode Settings › Accounts}
    xcodebuild -project apple/flof.xcodeproj -scheme flof -configuration Release -destination "id=$UDID" \
      -derivedDataPath apple/build/device -allowProvisioningUpdates DEVELOPMENT_TEAM="$TEAM" -quiet build
    xcrun devicectl device install app --device "$UDID" apple/build/device/Build/Products/Release-iphoneos/flof.app
    xcrun devicectl device process launch --device "$UDID" dev.flof.ios
    ;;
  *)
    echo "build.sh: sim or device" >&2
    exit 1
    ;;
esac
