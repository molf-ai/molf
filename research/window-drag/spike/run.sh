#!/usr/bin/env bash
# One drag, across the boundary between two windows, on a display of our own.
#
# The question is not "does drag-and-drop work" — inside one window it plainly
# does. The question is what the application hears once the cursor has left the
# window it started in, and whether the other window hears anything at all.
set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
display="${MOLF_DISPLAY:-:99}"
out="${MOLF_OUT:-/tmp/molf-window-drag}"
mkdir -p "$out"

cleanup() { jobs -p | xargs -r kill 2>/dev/null || true; }
trap cleanup EXIT

Xvfb "$display" -screen 0 1280x800x24 >"$out/xvfb.log" 2>&1 &
sleep 1

MOLF_QUIT_MS="${MOLF_QUIT_MS:-12000}" DISPLAY="$display" WAYLAND_DISPLAY= \
  "$here/target/release/molf-window-drag" >"$out/log" 2>&1 &
app=$!
sleep 3

# Window 0 sits at (100,100) 400x300, window 1 at (700,100). Press inside the
# first, walk right through the gap between them, release inside the second.
export DISPLAY="$display"

# 1. Из окна 0 в окно 1: перенос между окнами.
xdotool mousemove 300 250
xdotool mousedown 1
for x in 350 450 520 620 700 800 900; do
  xdotool mousemove "$x" 250
  sleep 0.15
done
xdotool mouseup 1
sleep 1.5

# 2. Из окна 1 в пустоту: отрыв. Вкладка теперь там.
xdotool mousemove 900 250
xdotool mousedown 1
for step in "800 350" "700 450" "620 550" "600 600"; do
  # shellcheck disable=SC2086
  xdotool mousemove $step
  sleep 0.15
done
xdotool mouseup 1
sleep 2

# 3. Из оторванного окна обратно в окно 0: прикрепление.
xdotool mousemove 620 640
xdotool mousedown 1
for step in "550 500" "450 400" "350 300" "300 250"; do
  # shellcheck disable=SC2086
  xdotool mousemove $step
  sleep 0.15
done
xdotool mouseup 1
sleep 1.5

kill "$app" 2>/dev/null || true
wait "$app" 2>/dev/null || true
cat "$out/log"
