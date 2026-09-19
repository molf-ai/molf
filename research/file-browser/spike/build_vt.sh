#!/usr/bin/env bash
# Builds libghostty-vt from the read-only clone in references/ without writing
# into it. The FFI and key map were checked against the pinned revision below.
#
#   ./build_vt.sh [zig-target]      # default: host
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ghostty="$here/../../../references/ghostty"
target="${1:-}"
out="${VT_OUT:-$here/vt-out${target:+-$target}}"
[ -d "$ghostty" ] || { echo "no ghostty clone at $ghostty" >&2; exit 1; }
expected="76e568b475fe88f5506be33ad1a684f3c1eae85e"
actual="$(git -C "$ghostty" rev-parse HEAD)"
[ "$actual" = "$expected" ] || { echo "Ghostty revision mismatch: expected $expected, got $actual; recheck the FFI before rebuilding" >&2; exit 1; }
args=(build -Demit-lib-vt=true -Doptimize=ReleaseFast
      --prefix "$out" --cache-dir "$out/.cache" --global-cache-dir "$out/.global-cache")
[ -n "$target" ] && args+=("-Dtarget=$target")
( cd "$ghostty" && zig "${args[@]}" )
echo "GHOSTTY_VT_LIB_DIR=$out/lib"
