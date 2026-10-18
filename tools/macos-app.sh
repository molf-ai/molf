#!/usr/bin/env bash
# Builds flof.app from the release binaries without Nix: the bundle
# nix/macos-app.nix makes for molf (A10b) — Info.plist, the .icns, and both
# `molf` and `molf-server` side by side in Contents/MacOS — under flof's name
# and identifier (both in assets/macos/Info.plist), installed to
# /Applications, where the window looks for its server (RM4, reach.rs).
# Usage: tools/macos-app.sh [dest]   (default /Applications)
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
dest="${1:-/Applications}"
release="$root/target/release"
for bin in molf molf-server; do
  [ -x "$release/$bin" ] || { echo "no $release/$bin: cargo build --release -p $bin first" >&2; exit 1; }
done

version="$(cd "$root" && git describe --always --dirty 2>/dev/null || echo dev)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
app="$work/flof.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
sed -e "s/@version@/$version/g" "$root/assets/macos/Info.plist" >"$app/Contents/Info.plist"

# The rounded square sits in an 824px box on the 1024px canvas, as in the
# Nix build, or the icon stands a fifth larger than the rest of the Dock.
iconset="$work/molf.iconset"
mkdir -p "$iconset"
sips -Z 824 "$root/assets/icon/molf.png" --out "$work/824.png" >/dev/null
sips -p 1024 1024 "$work/824.png" --out "$work/1024.png" >/dev/null
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$work/1024.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$work/1024.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/molf.icns"

# With Xcode, the layered icon (assets/icon/flof.icon, made for Icon
# Composer) becomes Assets.car: macOS 26 draws it as Liquid Glass and can
# tint it, clear it or darken it like the system's own icons, which a flat
# .icns cannot do. The .icns above stays for an older system and for
# Command Line Tools alone.
if xcrun --find actool >/dev/null 2>&1; then
  xcrun actool "$root/assets/icon/flof.icon" --compile "$app/Contents/Resources" \
    --app-icon flof --platform macosx --minimum-deployment-target 13.0 \
    --output-partial-info-plist "$work/icon.plist" >/dev/null
  /usr/libexec/PlistBuddy -c "Set :CFBundleIconFile flof" "$app/Contents/Info.plist"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIconName string flof" "$app/Contents/Info.plist"
fi

cp "$release/molf" "$release/molf-server" "$app/Contents/MacOS/"
# A stable identity keeps macOS's privacy answers (Documents, microphone)
# across rebuilds: an ad-hoc signature is a new app to TCC every time
# (flof). FLOF_SIGN_IDENTITY names one; otherwise the first valid Apple
# Development identity of the keychain, else ad-hoc.
identity="${FLOF_SIGN_IDENTITY:-$(security find-identity -v -p codesigning 2>/dev/null | awk -F'"' '/Apple Development/ {print $2; exit}')}"
codesign --force --deep --sign "${identity:--}" "$app"

rm -rf "$dest/flof.app"
mv "$app" "$dest/flof.app"
echo "$dest/flof.app ($version)"
