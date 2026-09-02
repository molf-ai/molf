#!/usr/bin/env bash
# The dock's own tab drag, released outside the window: a new window (W10);
# dragged back over the first window: back in (W12). The dock knows nothing of
# windows; the window root watches its drag.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-/tmp/molf-tearoff}"
rm -rf "$OUT"; mkdir -p "$OUT/state" "$OUT/config"
BIN="$here/target/release/molf"
export DISPLAY=:90 WAYLAND_DISPLAY= MOLF_TRACE=1
Xvfb :90 -screen 0 2400x1400x24 >/dev/null 2>&1 &
XPID=$!
trap 'kill $XPID 2>/dev/null || true' EXIT
sleep 1
shot() { import -window root "$OUT/$1.png"; echo "shot $1"; }
keys() { xdotool key --delay 150 "$@"; }
drag() { xdotool mousemove "$1" "$2" mousedown 1; sleep 0.25; xdotool mousemove "$(($1+15))" "$(($2+8))"; sleep 0.25; xdotool mousemove "$(($3-40))" "$(($4-20))"; sleep 0.25; xdotool mousemove "$3" "$4"; sleep 0.4; xdotool mouseup 1; sleep 1.5; }
state() { python3 -c "
import json;d=json.load(open('$OUT/state/state.json'))
print('  windows', [(w['id'], [int(b) for b in w['bounds']]) for w in d['windows']], 'sessions', [(s['tab'], s['window']) for s in d['sessions']])"; }
MOLF_QUIT_MS=40000 "$BIN" --fresh --state-dir "$OUT/state" --config-dir "$OUT/config" --cwd /tmp > "$OUT/run.log" 2>&1 &
APID=$!
sleep 3
WIN=$(xdotool search --sync --name 'molf' | head -1); xdotool windowfocus --sync "$WIN"
xdotool type --delay 40 'echo alive-two'; keys Return; sleep 0.3
keys ctrl+shift+t; sleep 1.0
echo "start:"; sleep 0.5; state
shot 1-two-tabs
# Window at (120,80) 1280x800; title bar 34, left dock 300 → tab 2 at about (580, 130).
drag 580 130 1500 950 ; echo "after drag out:"; state
shot 2-torn-off
# The dock refuses to drag a lone tab out, so the way back is the command.
W2=$(xdotool search --name 'molf' | tail -1); xdotool windowfocus --sync "$W2"; sleep 0.3
keys ctrl+shift+n; sleep 1.5; echo "after reattach:"; state
shot 3-back
kill $APID; wait $APID 2>/dev/null || true
grep -vE 'git /|screens' "$OUT/run.log" | head -5
