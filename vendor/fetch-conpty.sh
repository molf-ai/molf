#!/usr/bin/env bash
# Puts molf's own ConPTY — conpty.dll and OpenConsole.exe for x64 from
# Microsoft's NuGet package, MIT — into vendor/conpty (spec/windows.md,
# slice 2). Not committed, like vendor/ghostty: the pin is here. The Windows
# daemon loads it from beside its program, or from MOLF_CONPTY.
set -euo pipefail
VERSION=1.25.260930003
SHA256=02b07b349af66d801159bdf9e440d4a1ce78bb951f37fc8609731665afdae7ee
here="$(cd "$(dirname "$0")" && pwd)"
dest="$here/conpty"

if [ "$(cat "$dest/.version" 2>/dev/null || true)" = "$VERSION" ]; then
  exit 0
fi
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
curl -fsSL -o "$work/conpty.nupkg" \
  "https://api.nuget.org/v3-flatcontainer/microsoft.windows.console.conpty/$VERSION/microsoft.windows.console.conpty.$VERSION.nupkg"
if [ "$(sha256sum "$work/conpty.nupkg" | cut -d' ' -f1)" != "$SHA256" ]; then
  echo "vendor/fetch-conpty.sh: the package does not match its pin" >&2
  exit 1
fi
unzip -q -o "$work/conpty.nupkg" runtimes/win-x64/native/conpty.dll build/native/runtimes/x64/OpenConsole.exe -d "$work/x"
rm -rf "$dest"
mkdir -p "$dest"
cp "$work/x/runtimes/win-x64/native/conpty.dll" "$work/x/build/native/runtimes/x64/OpenConsole.exe" "$dest/"
echo "$VERSION" >"$dest/.version"
echo "vendor/conpty at $VERSION"
