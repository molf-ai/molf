#!/usr/bin/env bash
# Runs the demo on a virtual display, types a few commands into it and takes a
# picture. On a virtual display rather than the real one so the run is
# repeatable and does not steal the focus of whoever is watching.
#
#   ./screenshot.sh [out.png]
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../../.." && pwd)"
out="${1:-$here/../../screenshots/gpui-demo.png}"
snapshot="${MOLF_SNAPSHOT:-/tmp/molf-demo-shot.snap}"
attach="${MOLF_ATTACH:-}"
if [ -n "$attach" ]; then
    input=${MOLF_INPUT:-'echo "и сессия продолжается в новом процессе"\n'}
else
    input=${MOLF_INPUT:-'PS1="molf$ "\nls --color=always\nprintf "\033[1;36mengine:\033[0m libghostty-vt   \033[1;33mhost:\033[0m GPUI\n"\nfor i in 1 2 3; do printf "\033[42m OK \033[0m шаг $i · вывод идёт через движок\n"; done\n'}
fi

unset WAYLAND_DISPLAY
export MOLF_QUIT_MS="${MOLF_QUIT_MS:-20000}"

run() {
    # The input goes into the pty the same way a keystroke would: a virtual
    # display has no window manager to give the keyboard focus to, so xdotool
    # would type into nothing. Real keyboard input is checked by running the
    # demo on a real display.
    # --snapshot-after does what F5 does, on a timer: with no window manager
    # there is nobody to give the window keyboard focus, so a synthetic F5
    # would go nowhere.
    "$here/target/release/molf-terminal-demo" \
        --cmd "cd $repo && sh -i" --snapshot "$snapshot" --input "$input" \
        --snapshot-after 7000 $attach &
    local app=$!
    sleep 9

    import -window root "$out"
    kill "$app" 2>/dev/null || true
    wait "$app" 2>/dev/null || true
}

mkdir -p "$(dirname "$out")"
xvfb-run -a -s "-screen 0 1200x760x24" bash -c "$(declare -f run); here='$here'; repo='$repo'; out='$out'; snapshot='$snapshot'; attach='$attach'; input='$input'; run"
echo "снимок: $out"
[ -f "$snapshot" ] && echo "снимок сессии: $(stat -c%s "$snapshot") байт -> $snapshot"
