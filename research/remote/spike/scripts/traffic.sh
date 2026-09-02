#!/usr/bin/env bash
# Every traffic measurement in one go: how much a screen-update protocol
# carries next to what a raw byte stream would have had to.
#
# The `pty bytes` column is what the program actually wrote into the terminal,
# read back from the daemon. That is the raw-stream baseline, and it is
# generous to the raw stream: a real one would carry envelopes of its own.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$here/target/release/molf"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"

# Start from this build's daemon, not whatever is still running.
"$BIN" stop >/dev/null 2>&1 || true
sleep 1

TRICKLE='for i in $(seq 1 40); do echo "step $i: doing something reasonably long that wraps"; sleep 0.05; done'
REDRAW='for i in $(seq 1 300); do clear; seq 1 39 | sed "s/^/row-$i-/"; done'
BUILD='seq 1 4000 | sed "s/^/   Compiling crate-/"'

run() {
  echo
  echo "### $1"
  shift
  "$BIN" bench "$@"
}

run "flood: seq 1 200000" "seq 1 200000" --settle=4000
run "build-shaped: 4000 lines at once" "$BUILD" --settle=3000
run "trickle: 40 lines, one every 50ms" "$TRICKLE" --settle=4000
run "trickle at a phone's pace" "$TRICKLE" --settle=4000 --interval=250
run "worst case: the whole screen, 300 times" "$REDRAW" --settle=4000
run "worst case at a phone's pace" "$REDRAW" --settle=4000 --interval=250

echo
echo "### connect"
"$BIN" status
