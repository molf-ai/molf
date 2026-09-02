#!/usr/bin/env bash
# The assembly's window, with the daemon underneath it.
#
# What this proves, in order: the window starts a daemon out of its own
# executable and the whole interface comes up on it (dock, panels, tabs,
# projects, git); typing reaches the pty and the screen comes back from a copy;
# the wheel scrolls history that lives on the daemon; killing the window leaves
# the session alive; a second window adopts it with the same screen.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-/tmp/molf-remote-window}"
rm -rf "$OUT"; mkdir -p "$OUT/state" "$OUT/config"
BIN="$here/target/release/molf-window"
CLI="$here/target/release/molf"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
export DISPLAY=:92 WAYLAND_DISPLAY= MOLF_TRACE=1

# A daemon left over from another run would make every claim below vacuous —
# and worse, one from a previous build answers new calls by ignoring them,
# which looks exactly like a broken feature.
"$CLI" stop >/dev/null 2>&1 || true
sleep 2

Xvfb :92 -screen 0 1600x1000x24 >/dev/null 2>&1 &
XPID=$!
trap 'kill $XPID 2>/dev/null || true' EXIT
sleep 1
shot() { import -window root "$OUT/$1.png"; echo "shot $1"; }
keys() { xdotool key --delay 150 "$@"; }

echo "--- window 1: it starts the daemon itself ---"
MOLF_QUIT_MS=40000 "$BIN" --fresh --state-dir "$OUT/state" --config-dir "$OUT/config" \
  --cwd "$here/../../.." > "$OUT/window1.log" 2>&1 &
W1=$!
sleep 5
WIN=$(xdotool search --sync --name 'molf' | head -1)
xdotool windowfocus --sync "$WIN"
xdotool type --delay 40 'seq 1 500 | sed "s/^/history line /"'
xdotool key Return
sleep 1.5
shot 1-output

echo "--- the wheel scrolls history that lives on the daemon ---"
# Over the pane that has the output, and before anything splits it.
xdotool mousemove 800 500
for _ in 1 2 3 4 5 6 7 8 9 10; do xdotool click 4; sleep 0.1; done
sleep 0.8
shot 2-scrolled-back

echo "--- and so does the scrollbar, dragged ---"
# The bar sits on the right edge of the terminal pane. Press near the bottom
# of the track, drag to the top, let go: the viewport must follow the thumb
# and stay where it was dropped.
# The track is only as tall as the terminal pane; pressing below it hits
# nothing, which is how the first attempt at this proved nothing at all.
BAR_X=1056
xdotool mousemove $BAR_X 700 mousedown 1
for y in 640 560 480 400 320 240 180; do xdotool mousemove $BAR_X $y; sleep 0.08; done
sleep 0.4
shot 3-scrollbar-dragged
xdotool mouseup 1
sleep 0.4
shot 4-after-release

for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do xdotool click 5; sleep 0.06; done
sleep 0.6
shot 5-back-at-the-bottom

echo "--- the panels: projects and source control ---"
keys ctrl+shift+b; sleep 1.2
shot 6-panels

echo "--- a split and a second tab ---"
keys ctrl+shift+d; sleep 1.0
keys ctrl+shift+t; sleep 1.2
shot 7-split-and-tab

echo "--- sessions on the daemon ---"
"$CLI" list | tee "$OUT/list-1.txt"

echo
echo "--- the window dies; the sessions must not ---"
kill -9 $W1 2>/dev/null || true
wait $W1 2>/dev/null || true
sleep 1
"$CLI" list | tee "$OUT/list-2.txt"
before=$(wc -l < "$OUT/list-1.txt"); after=$(wc -l < "$OUT/list-2.txt")
if [ "$before" != "$after" ] || ! grep -q alive "$OUT/list-2.txt"; then
  echo "FAIL: sessions died with the window ($before before, $after after)"; exit 1
fi
echo "OK: $after sessions before and after"

echo
echo "--- window 2: a different process adopts them ---"
MOLF_QUIT_MS=20000 "$BIN" --state-dir "$OUT/state" --config-dir "$OUT/config" \
  > "$OUT/window2.log" 2>&1 &
W2=$!
sleep 6
# The tab with the output is not the one the dock activates first; click it,
# or the screenshot proves nothing about what was adopted.
xdotool mousemove 487 130 click 1
sleep 1.5
shot 8-adopted
kill $W2 2>/dev/null || true
wait $W2 2>/dev/null || true

echo
echo "--- what the second window said on connecting ---"
head -2 "$OUT/window2.log"
echo "screenshots in $OUT"
