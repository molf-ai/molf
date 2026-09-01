#!/usr/bin/env bash
# The acceptance scenario of docs/requirements/windowing.md, by mouse: a tab
# dragged into the other pane, out of the window into a window of its own,
# and back — while the shell inside keeps its screen.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-/tmp/molf-drag}"
rm -rf "$OUT"; mkdir -p "$OUT/state" "$OUT/config"
BIN="$here/target/release/molf"
export DISPLAY=:94 WAYLAND_DISPLAY= MOLF_TRACE=1
Xvfb :94 -screen 0 1600x1000x24 >/dev/null 2>&1 &
XPID=$!
trap 'kill $XPID 2>/dev/null || true' EXIT
sleep 1
shot() { import -window root "$OUT/$1.png"; echo "shot $1"; }
keys() { xdotool key --delay 150 "$@"; }
drag() { xdotool mousemove "$1" "$2" mousedown 1; sleep 0.2; xdotool mousemove "$(($1+12))" "$(($2+6))"; sleep 0.2; xdotool mousemove "$3" "$4"; sleep 0.3; xdotool mouseup 1; sleep 1.2; }
state() { python3 -c "
import json;d=json.load(open('$OUT/state/state.json'))
for w in d['windows']:
    panes={k:v['tabs'] for k,v in w['tree']['panes'].items()}
    print('  window', w['id'], 'bounds', [int(b) for b in w['bounds']], 'panes', panes)"; }

MOLF_QUIT_MS=40000 "$BIN" --fresh --state-dir "$OUT/state" --config-dir "$OUT/config" --cwd /tmp > "$OUT/run.log" 2>&1 &
APID=$!
sleep 2.5
WIN=$(xdotool search --sync --name '^molf$' | head -1); xdotool windowfocus --sync "$WIN"
xdotool type --delay 40 'echo alive-one'; keys Return; sleep 0.3
keys ctrl+shift+t; sleep 0.6                       # tab 2 in pane 1
keys ctrl+shift+d; sleep 0.8                       # pane 2 with tab 3
echo "before:"; sleep 0.5; state
# Window sits at (120,80), 1280x800, no docks: pane 1 is x 120..758, pane 2 x 762..1400; strip y ≈ 95.
drag 200 95 1000 400                               # tab 1 (alive-one) → pane 2
echo "after drag into pane 2:"; state
shot 1-into-pane
drag 1000 95 1500 560                              # a tab of pane 2 → outside the window → new window
echo "after drag out:"; state
shot 2-torn-off
# The new window opens at (1440, 540); its lone tab sits near (1540, 555).
drag 1540 555 400 400                              # back into pane 1 of window 1
echo "after drag back:"; state
shot 3-back
kill $APID; wait $APID 2>/dev/null || true
grep -vE 'git /|screens' "$OUT/run.log" | head
