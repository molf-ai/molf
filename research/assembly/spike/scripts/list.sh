#!/usr/bin/env bash
# The projects list with projects made by hand (D22): a fresh start is one
# free session and no project; "New project…" registers the repository the
# terminal is in and files nothing; "Move to…" files the session; a `cd`
# elsewhere changes the second line and nothing else; the keyboard renames;
# a second window shows the same list with labels. Screenshots plus the
# state file at the end.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-/tmp/molf-list}"
rm -rf "$OUT"; mkdir -p "$OUT/state" "$OUT/config"
BIN="$here/target/release/molf"
export DISPLAY=:92 WAYLAND_DISPLAY= MOLF_TRACE=1
Xvfb :92 -screen 0 1600x1000x24 >/dev/null 2>&1 &
XPID=$!
trap 'kill $XPID 2>/dev/null || true' EXIT
sleep 1
shot() { import -window root "$OUT/$1.png"; echo "shot $1"; }
keys() { xdotool key --delay 150 "$@"; }
# A plain shell without integration: the folder comes from /proc, two
# agreeing readings two seconds apart.
cat > "$OUT/config/settings.json" <<EOF
{ "terminal": { "shell": "/bin/sh" } }
EOF
MOLF_QUIT_MS=90000 "$BIN" --fresh --state-dir "$OUT/state" --config-dir "$OUT/config" --cwd "$here/../../.." > "$OUT/run.log" 2>&1 &
APID=$!
sleep 3
WIN=$(xdotool search --sync --name '^molf$' | head -1); xdotool windowfocus --sync "$WIN"
xdotool type --delay 40 'echo hello'; keys Return; sleep 0.5
shot 1-free-session
# "New project…": the dialog is prefilled with the repository root.
keys ctrl+shift+o; sleep 1.0
shot 2-new-project-dialog
keys Return; sleep 0.8
shot 3-project-made-session-still-free
# "Move to…": the picker files the session under the project.
keys ctrl+shift+m; sleep 0.8
xdotool type --delay 40 'molf'; sleep 0.3
keys Return; sleep 0.8
shot 4-filed-under-project
# A cd into an unregistered folder: the second line shows it, nothing moves.
xdotool type --delay 40 'cd /tmp'; keys Return
sleep 5
shot 5-cd-elsewhere-no-mark
# Into the list (the cursor lands on the active session), rename it, back.
keys ctrl+shift+b; sleep 0.5
keys F2; sleep 0.5
xdotool type --delay 40 'renamed by hand'; keys Return; sleep 0.5
shot 6-renamed
keys Escape; sleep 0.3
# "Close tab" keeps the session (D23): it stays in the list, marked closed,
# and the list takes the focus; Enter on the row opens it again here.
keys ctrl+shift+w; sleep 1.0
shot 7-closed-tab-listed
keys Return; sleep 1.0
shot 8-reopened
# A new terminal inherits the project (П4); its list row is dragged out of
# the window with the mouse and gets a window of its own.
keys ctrl+shift+t; sleep 1.0
xdotool mousemove 250 240; sleep 0.2
xdotool mousedown 1; sleep 0.2
for x in 300 400 600 900 1200 1450 1500; do xdotool mousemove $x 950; sleep 0.08; done
sleep 0.2; xdotool mouseup 1; sleep 1.5
W2=$(xdotool search --name 'molf.*2' | tail -1)
[ -n "$W2" ] && xdotool windowmove --sync "$W2" 760 420 || true; sleep 0.8
shot 9-row-dragged-to-window
kill $APID; wait $APID 2>/dev/null || true
echo "--- log ---"; grep -vE 'git /|screens|terminal [0-9]+:' "$OUT/run.log" | head -30
python3 -c "
import json;d=json.load(open('$OUT/state/state.json'))
print('version', d['version'])
print('projects', [(p['root'], p.get('name'), p['color']) for p in d['projects']])
print('sessions', [(s['tab'], s['window'], s.get('home'), s.get('user_name'), s.get('default_name'), s['cwd']) for s in d['sessions']])"
