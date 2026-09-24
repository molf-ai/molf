#!/usr/bin/env bash
# Clones the Ghostty tree that libghostty-vt is built from into vendor/ghostty,
# at the pinned commit (A9). The tree is not committed to molf (D82): the pin
# lives here, and changing it means editing PIN and running this again — and
# moving the `ghostty` input in flake.nix to the same commit, since the Nix
# package builds libghostty-vt from that copy of the tree (D103).
set -euo pipefail
PIN=76e568b475fe88f5506be33ad1a684f3c1eae85e
dest="$(cd "$(dirname "$0")" && pwd)/ghostty"

if [ "$(git -C "$dest" rev-parse HEAD 2>/dev/null || true)" = "$PIN" ]; then
  echo "vendor/ghostty already at $PIN"
  exit 0
fi

rm -rf "$dest"
git init --quiet "$dest"
git -C "$dest" fetch --quiet --depth 1 https://github.com/ghostty-org/ghostty "$PIN"
git -C "$dest" checkout --quiet --detach FETCH_HEAD
echo "vendor/ghostty at $PIN"
