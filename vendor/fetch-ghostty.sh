#!/usr/bin/env bash
# Clones the Ghostty tree that libghostty-vt is built from into vendor/ghostty,
# at the commit pinned in vendor/ghostty.toml (A9). The tree is not committed
# to molf (D82); the pin is shared with the Nix package (D273), so changing it
# means editing that file and running this again.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
rev="$(sed -n 's/^rev = "\(.*\)"$/\1/p' "$here/ghostty.toml")"
dest="$here/ghostty"

if [ "$(git -C "$dest" rev-parse HEAD 2>/dev/null || true)" = "$rev" ]; then
  echo "vendor/ghostty already at $rev"
  exit 0
fi

rm -rf "$dest"
git init --quiet "$dest"
git -C "$dest" fetch --quiet --depth 1 https://github.com/ghostty-org/ghostty "$rev"
git -C "$dest" checkout --quiet --detach FETCH_HEAD
echo "vendor/ghostty at $rev"
