#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
case "${CONFIGURATION:-Debug}" in
  Release) PROFILE=release OUT=release ;;
  *) PROFILE=dev OUT=debug ;;
esac
env -i HOME="$HOME" PATH="$HOME/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin" MACOSX_DEPLOYMENT_TARGET=26.0 cargo build -p molf -p molf-hook --profile $PROFILE
DIR="$TARGET_BUILD_DIR/$EXECUTABLE_FOLDER_PATH"
KEPT="${TARGET_TEMP_DIR:?}"
mkdir -p "$KEPT"
place() {
  cmp -s "$1" "$KEPT/$2" && [ -e "$DIR/$2" ] && return
  cp "$1" "$KEPT/$2"
  cp "$1" "$DIR/$2.new"
  codesign --force --options runtime --timestamp=none --entitlements apple/Mac/molf.entitlements --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" "$DIR/$2.new"
  mv -f "$DIR/$2.new" "$DIR/$2"
}
place target/$OUT/molf molf-daemon
place target/$OUT/molf-hook molf-hook
AGENTS="$TARGET_BUILD_DIR/$CONTENTS_FOLDER_PATH/Library/LaunchAgents"
mkdir -p "$AGENTS"
cmp -s apple/Mac/su.molf.daemon.plist "$AGENTS/su.molf.daemon.plist" || cp apple/Mac/su.molf.daemon.plist "$AGENTS/su.molf.daemon.plist"
