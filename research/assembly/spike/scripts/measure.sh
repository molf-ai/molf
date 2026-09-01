#!/usr/bin/env bash
# Cost of the assembly: memory and threads per session, processor at rest,
# output throughput and the renderer's frame cost. Numbers go to stdout.
#
#   OUT=/tmp/molf-measure ./scripts/measure.sh
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-/tmp/molf-measure}"
rm -rf "$OUT"; mkdir -p "$OUT/state" "$OUT/config"
BIN="$here/target/release/molf"
export DISPLAY=:96 WAYLAND_DISPLAY= MOLF_TRACE=1
Xvfb :96 -screen 0 1600x1000x24 >/dev/null 2>&1 &
XPID=$!
trap 'kill $XPID 2>/dev/null || true' EXIT
sleep 1
rss() { awk '/VmRSS/{print $2}' /proc/$1/status; }
threads() { awk '/Threads/{print $2}' /proc/$1/status; }
cpu_ticks() { awk '{print $14+$15}' /proc/$1/stat; }
keys() { xdotool key --delay 150 "$@"; }

MOLF_QUIT_MS=90000 "$BIN" --fresh --state-dir "$OUT/state" --config-dir "$OUT/config" --cwd /tmp > "$OUT/run.log" 2>&1 &
APID=$!
sleep 2.5
WIN=$(xdotool search --sync --name '^molf$' | head -1); xdotool windowfocus --sync "$WIN"
sleep 1
echo "1 session: rss $(rss $APID) KB, threads $(threads $APID)"
T0=$(cpu_ticks $APID); sleep 5; T1=$(cpu_ticks $APID)
echo "idle, 1 session: $((T1-T0)) ticks in 5 s ($(getconf CLK_TCK) ticks/s)"

for i in $(seq 1 19); do keys ctrl+shift+t; sleep 0.25; done
sleep 2
echo "20 sessions: rss $(rss $APID) KB, threads $(threads $APID)"
T0=$(cpu_ticks $APID); sleep 5; T1=$(cpu_ticks $APID)
echo "idle, 20 sessions: $((T1-T0)) ticks in 5 s"

# Throughput: a flood of output into the active tab, timed by the shell itself.
xdotool type --delay 30 'time (seq 1 200000; echo done) > /dev/tty'; keys Return
sleep 8
T0=$(cpu_ticks $APID)
xdotool type --delay 30 'time (seq 1 200000) '; keys Return
sleep 6
T1=$(cpu_ticks $APID)
echo "flood: $((T1-T0)) ticks during the second flood (6 s window)"
import -window root "$OUT/flood.png"
kill $APID; wait $APID 2>/dev/null || true
echo "--- trace ---"; grep -E 'terminal .* renders|screens:' "$OUT/run.log" | tail -8
