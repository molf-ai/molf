#!/usr/bin/env bash
# Builds libghostty-vt from the read-only clone in references/ without writing
# anything into it: Zig's build cache and install prefix are both redirected
# out of the tree.
#
#   ./build_vt.sh [zig-target]      # default: host
#
# Prints the directory to pass as GHOSTTY_VT_LIB_DIR.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
ghostty="$here/../../../references/ghostty"
target="${1:-}"
out="${VT_OUT:-$here/vt-out${target:+-$target}}"

[ -d "$ghostty" ] || { echo "нет клона ghostty: $ghostty" >&2; exit 1; }

args=(build -Demit-lib-vt=true -Doptimize=ReleaseFast
      --prefix "$out"
      --cache-dir "$out/.cache"
      --global-cache-dir "$out/.global-cache")
[ -n "$target" ] && args+=("-Dtarget=$target")

( cd "$ghostty" && zig "${args[@]}" )

echo "GHOSTTY_VT_LIB_DIR=$out/lib"
