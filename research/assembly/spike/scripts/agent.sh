#!/usr/bin/env bash
# Runs a fake `claude` inside a molf terminal and watches its state travel:
# shim → --settings hooks → molf-hook → socket → sidebar.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-/tmp/molf-agent}"
rm -rf "$OUT"; mkdir -p "$OUT/state" "$OUT/config"
BIN="$here/target/release/molf"
export DISPLAY=:95 WAYLAND_DISPLAY= MOLF_TRACE=1
# The fake comes first so the shim finds it before the real Claude Code.
export PATH="$here/scripts/fake-bin:$PATH"
Xvfb :95 -screen 0 1400x900x24 >/dev/null 2>&1 &
XPID=$!
trap 'kill $XPID 2>/dev/null || true' EXIT
sleep 1
shot() { import -window root "$OUT/$1.png"; echo "shot $1"; }
keys() { xdotool key --delay 150 "$@"; }
MOLF_QUIT_MS=20000 "$BIN" --fresh --state-dir "$OUT/state" --config-dir "$OUT/config" --cwd "$here" > "$OUT/run.log" 2>&1 &
APID=$!
sleep 2.5
WIN=$(xdotool search --sync --name '^molf$' | head -1); xdotool windowfocus --sync "$WIN"
keys ctrl+shift+b; sleep 0.5
xdotool type --delay 40 'claude'; keys Return
sleep 1.8; shot 1-working
sleep 3.0; shot 2-waiting
sleep 3.5; shot 3-done
wait $APID || true
echo "--- hooks seen ---"; grep -E 'hook ' "$OUT/run.log"
echo "--- shim ---"; cat "$OUT/state/bin/claude" | head -3; ls -la "$OUT/state"
