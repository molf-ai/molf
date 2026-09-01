#!/usr/bin/env bash
# Builds the corpora both engines are measured on. Corpora are not committed:
# they are tens of megabytes and every one of them is reproducible from this
# script plus the reference clones.
#
#   ./make_corpus.sh            # writes ./corpus/*.vt
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
refs="$here/../../../references"
out="$here/corpus"
mkdir -p "$out"

# 1. Recordings from alacritty's own reference tests. These were captured for
#    somebody else's purpose long before this spike existed, which is exactly
#    what makes them worth using.
for name in vim_24bitcolors_bce vim_large_window_scroll tmux_htop tmux_git_log zsh_tab_completion; do
    src="$refs/alacritty/alacritty_terminal/tests/ref/$name/alacritty.recording"
    [ -f "$src" ] && cp "$src" "$out/ref_$name.vt"
done

# 2. Plain text, no escapes: the floor of what a parser has to do. Real source
#    files rather than generated filler, because line lengths and utf-8 density
#    are what the parser reacts to.
find "$refs/zed/crates" -name '*.rs' -size +4k -print0 2>/dev/null \
    | head -z -n 4000 \
    | xargs -0 cat 2>/dev/null \
    | head -c 33554432 > "$out/plain.vt"

# 3. Colored output of a real tool over a real tree: SGR every few bytes.
(cd "$refs/zed" && rg --color=always -n "fn " crates 2>/dev/null || true) \
    | head -c 33554432 > "$out/color.vt"

# 4. A real build log with color, captured through a pty so it looks exactly
#    like what a terminal receives.
if command -v script >/dev/null; then
    (cd "$here/bench" && script -qec "cargo build --release --color=always -v" /dev/null 2>/dev/null || true) \
        > "$out/build.vt" || true
fi

ls -l "$out"
