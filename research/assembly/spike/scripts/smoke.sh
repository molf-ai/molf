#!/usr/bin/env bash
# Drives the assembled application on a virtual display: types into the
# terminal, opens the panels, splits, adds a tab, detaches it, kills the
# process with -9 and starts it again. Screenshots land in $OUT.
#
#   OUT=/tmp/molf-smoke ./scripts/smoke.sh
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-/tmp/molf-smoke}"
rm -rf "$OUT"; mkdir -p "$OUT/state" "$OUT/config"
BIN="$here/target/release/molf"
export DISPLAY=:97 WAYLAND_DISPLAY= MOLF_TRACE=1
Xvfb :97 -screen 0 1600x1000x24 >/dev/null 2>&1 &
XPID=$!
trap 'kill $XPID 2>/dev/null || true' EXIT
sleep 1

shot() { import -window root "$OUT/$1.png"; echo "shot $1"; }
focus() {
  # No window manager on Xvfb: focus is set on the X server directly.
  local id
  id=$(xdotool search --sync --name '^molf$' | head -1)
  xdotool windowfocus --sync "$id"
  echo "$id"
}
keys() { xdotool key --delay 120 "$@"; }

MOLF_QUIT_MS=60000 "$BIN" --fresh --state-dir "$OUT/state" --config-dir "$OUT/config" --cwd "$here" > "$OUT/run1.log" 2>&1 &
APID=$!
sleep 2.5
WIN=$(focus); echo "window $WIN"
xdotool type --delay 40 'echo hello from molf'; keys Return
sleep 0.5
keys ctrl+shift+b; sleep 0.4
keys ctrl+shift+g; sleep 1.2
shot 1-panels
keys ctrl+shift+d; sleep 1.0            # split right: a second terminal
xdotool type --delay 40 'cd /tmp && ls | head -3'; keys Return; sleep 0.8
keys ctrl+shift+t; sleep 0.8            # third terminal, same pane
shot 2-split-and-tabs
keys ctrl+shift+n; sleep 1.5            # detach the active tab
shot 3-detached
sleep 1.2                               # let a screen snapshot land (5 s cadence)
kill -9 $APID; wait $APID 2>/dev/null || true
echo "killed -9"
sleep 0.5
MOLF_QUIT_MS=6000 "$BIN" --state-dir "$OUT/state" --config-dir "$OUT/config" > "$OUT/run2.log" 2>&1 &
APID=$!
sleep 3
shot 4-restored
wait $APID || true
echo "--- run1 ---"; cat "$OUT/run1.log"
echo "--- run2 ---"; cat "$OUT/run2.log"
echo "--- state ---"; python3 -c "
import json;d=json.load(open('$OUT/state/state.json'))
print('windows', [(w['id'], w['bounds'], len(w['tree']['panes'])) for w in d['windows']])
print('sessions', [(s['tab'], s['cwd'], s['screen']) for s in d['sessions']])
print('projects', [(p['root'], p['pinned']) for p in d['projects']])"
ls -la "$OUT/state/sessions"
