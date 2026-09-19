#!/usr/bin/env bash
# Puts the Ghostty tree that libghostty-vt is built from into vendor/ghostty,
# at the pinned commit (A11), without the parts of the application that the
# library build never reads.
#
#   vendor/fetch-ghostty.sh            # from references/ghostty if present, else from GitHub
#
# Only top-level directories are dropped: the nested `test/` directories inside
# zig-pkg/ are imported by build scripts and `zig build` fails without them.
set -euo pipefail
PIN=76e568b475fe88f5506be33ad1a684f3c1eae85e
here="$(cd "$(dirname "$0")" && pwd)"
dest="$here/ghostty"
src="$here/../references/ghostty"

if [ ! -d "$src/.git" ]; then
  src="$(mktemp -d)"
  trap 'rm -rf "$src"' EXIT
  git clone --quiet https://github.com/ghostty-org/ghostty "$src"
fi
actual="$(git -C "$src" rev-parse HEAD)"
if [ "$actual" != "$PIN" ]; then
  echo "checking out $PIN (was $actual) in a temporary worktree" >&2
  work="$(mktemp -d)"
  git -C "$src" worktree add --quiet --detach "$work" "$PIN"
  trap 'git -C "$src" worktree remove --force "$work" 2>/dev/null || true' EXIT
  src="$work"
fi

rm -rf "$dest"
rsync -a \
  --exclude /.git --exclude /.github --exclude /macos --exclude /images \
  --exclude /test --exclude /po --exclude /example --exclude /dist \
  "$src/" "$dest/"
echo "$PIN" > "$dest/.molf-pin"
echo "vendor/ghostty at $PIN ($(du -sh "$dest" | cut -f1))"
