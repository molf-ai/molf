#!/usr/bin/env bash
# Clones the Ghostty tree that libghostty-vt is built from into vendor/ghostty,
# at the pinned commit (A9). The tree is not committed to molf (D82): the pin
# lives here, and changing it means editing PIN and running this again — and
# moving the `ghostty` input in flake.nix to the same commit, since the Nix
# package builds libghostty-vt from that copy of the tree (D103).
set -euo pipefail
PIN=5f5495826c7ad143c113c25f40cf2ef39d55e459
here="$(cd "$(dirname "$0")" && pwd)"
dest="$here/ghostty"
patch="$here/ghostty-mirror.patch"

patched() {
  git -C "$dest" apply --reverse --check "$patch" 2>/dev/null && return
  git -C "$dest" reset --quiet --hard
  git -C "$dest" clean --quiet --force -- src include
  git -C "$dest" apply --intent-to-add "$patch"
}

if [ "$(git -C "$dest" rev-parse HEAD 2>/dev/null || true)" = "$PIN" ]; then
  patched
  echo "vendor/ghostty already at $PIN"
  exit 0
fi

rm -rf "$dest"
git init --quiet "$dest"
git -C "$dest" fetch --quiet --depth 1 https://github.com/ghostty-org/ghostty "$PIN"
git -C "$dest" checkout --quiet --detach FETCH_HEAD
patched
echo "vendor/ghostty at $PIN"
