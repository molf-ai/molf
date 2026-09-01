#!/usr/bin/env bash
# Carrying things by mouse: a panel by its header into another dock, a tab
# onto a pane's edge to split it, a tab into another strip.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-/tmp/molf-dnd}"
rm -rf "$OUT"; mkdir -p "$OUT/state" "$OUT/config"
BIN="$here/target/release/molf"
export DISPLAY=:93 WAYLAND_DISPLAY= MOLF_TRACE=1
Xvfb :93 -screen 0 1600x1000x24 >/dev/null 2>&1 &
XPID=$!
trap 'kill $XPID 2>/dev/null || true' EXIT
sleep 1
shot() { import -window root "$OUT/$1.png"; echo "shot $1"; }
keys() { xdotool key --delay 150 "$@"; }
drag() { xdotool mousemove "$1" "$2" mousedown 1; sleep 0.2; xdotool mousemove "$(($1+12))" "$(($2+6))"; sleep 0.25; xdotool mousemove "$3" "$4"; sleep 0.4; shot "$5-hover"; xdotool mouseup 1; sleep 1.0; }
state() { python3 -c "
import json;d=json.load(open('$OUT/state/state.json'))
for w in d['windows']:
    panes={k:v['tabs'] for k,v in w['tree']['panes'].items()}
    docks={s:(d2['open'],d2['panels']) for s,d2 in w['docks'].items()}
    print('  window', w['id'], 'panes', panes, 'root', w['tree']['root']['kind'], 'docks', docks)"; }

MOLF_QUIT_MS=40000 "$BIN" --fresh --state-dir "$OUT/state" --config-dir "$OUT/config" --cwd /tmp > "$OUT/run.log" 2>&1 &
APID=$!
sleep 2.5
WIN=$(xdotool search --sync --name '^molf$' | head -1); xdotool windowfocus --sync "$WIN"
keys ctrl+shift+b; sleep 0.5                       # projects panel on the left
echo "start:"; sleep 0.4; state
# Window at (120,80) 1280x800; left dock 300 wide; its header at y≈95.
drag 250 95 1300 400 1-panel                       # projects header → right band
echo "after panel to the right:"; state
cat "$OUT/config/settings.json" 2>/dev/null || echo "(no settings written)"
keys ctrl+shift+t; sleep 0.6                       # tab 2 in the single pane
xdotool type --delay 40 'echo second'; keys Return; sleep 0.3
# Centre now spans x 120..1080 (right dock 320). Tab 2 sits at x≈450, y≈97.
drag 450 97 600 800 2-split-down                   # tab 2 → bottom edge → split down
echo "after split by drop:"; state
drag 250 97 600 700 3-into-strip                   # tab 1 → lower pane's middle → into its strip
echo "after drop into strip:"; state
shot 4-final
kill $APID; wait $APID 2>/dev/null || true
