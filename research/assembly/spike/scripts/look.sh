#!/usr/bin/env bash
# A look at the window on gpui-component: panels, a split, a second tab, the
# theme menu. Screenshots only; the dock's own state is opaque here.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-/tmp/molf-look}"
rm -rf "$OUT"; mkdir -p "$OUT/state" "$OUT/config"
BIN="$here/target/release/molf"
export DISPLAY=:91 WAYLAND_DISPLAY= MOLF_TRACE=1
Xvfb :91 -screen 0 1600x1000x24 >/dev/null 2>&1 &
XPID=$!
trap 'kill $XPID 2>/dev/null || true' EXIT
sleep 1
shot() { import -window root "$OUT/$1.png"; echo "shot $1"; }
keys() { xdotool key --delay 150 "$@"; }
MOLF_QUIT_MS=30000 "$BIN" --fresh --state-dir "$OUT/state" --config-dir "$OUT/config" --cwd "$here/../.." > "$OUT/run.log" 2>&1 &
APID=$!
sleep 3
WIN=$(xdotool search --sync --name 'molf' | head -1); xdotool windowfocus --sync "$WIN"
xdotool type --delay 40 'echo hello from gpui-component'; keys Return; sleep 0.5
shot 1-start
keys ctrl+shift+d; sleep 1.0
keys ctrl+shift+t; sleep 1.0
shot 2-split-and-tab
keys ctrl+shift+n; sleep 1.5
shot 3-detached
kill $APID; wait $APID 2>/dev/null || true
echo "--- log ---"; grep -vE 'git /|screens' "$OUT/run.log" | head -20
python3 -c "
import json;d=json.load(open('$OUT/state/state.json'))
print('windows', [(w['id'], [int(b) for b in w['bounds']], (w.get('dock') or {}).get('center',{}).get('panel_name')) for w in d['windows']])
print('sessions', [(s['tab'], s['window']) for s in d['sessions']])"
