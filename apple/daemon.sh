#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
case "${CONFIGURATION:-Debug}" in
  Release) PROFILE=release OUT=release ;;
  *) PROFILE=dev OUT=debug ;;
esac
env -i HOME="$HOME" PATH="$HOME/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin" MACOSX_DEPLOYMENT_TARGET=26.0 cargo build -p molf -p molf-hook --profile $PROFILE
DIR="$TARGET_BUILD_DIR/$EXECUTABLE_FOLDER_PATH"
cp target/$OUT/molf "$DIR/molf-daemon"
cp target/$OUT/molf-hook "$DIR/molf-hook"
for binary in "$DIR/molf-hook" "$DIR/molf-daemon"; do
  codesign --force --options runtime --timestamp=none --entitlements apple/Mac/molf.entitlements --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" "$binary"
done
