#!/usr/bin/env bash
# One isolated session: its own accessibility bus, its own registry, its own
# virtual display. The live desktop takes no part — otherwise the numbers would
# depend on what is open on screen, and the window would steal focus.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
display="${MOLF_DISPLAY:-:99}"
out="${MOLF_OUT:-/tmp/molf-a11y}"
mkdir -p "$out"

cleanup() { jobs -p | xargs -r kill 2>/dev/null || true; }
trap cleanup EXIT

Xvfb "$display" -screen 0 1280x800x24 >"$out/xvfb.log" 2>&1 &
sleep 1

"$MOLF_ATSPI_LIBEXEC/at-spi-bus-launcher" --launch-immediately >"$out/bus.log" 2>&1 &
sleep 1
"$MOLF_ATSPI_LIBEXEC/at-spi2-registryd" >"$out/registry.log" 2>&1 &
sleep 1

echo "-- accessibility bus --"
gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
  --method org.a11y.Bus.GetAddress 2>&1 | head -2 || echo "org.a11y.Bus does not answer"

if [ -n "${MOLF_NO_DRIVER:-}" ]; then
  # The flag lives in the bus, not in the process: without clearing it, a
  # run "without accessibility" would measure the flag left by the last one.
  "$here/target/release/molf-a11y-driver" --off || true
fi

echo "-- the window --"
# MOLF_DEMO_ANIMATE and MOLF_DEMO_LINES are inherited from the environment.
export MOLF_A11Y_DUMP="$out/tree.json"
export MOLF_DEMO_QUIT_MS="${MOLF_DEMO_QUIT_MS:-20000}"
DISPLAY="$display" WAYLAND_DISPLAY= \
  "$here/target/release/molf-a11y-demo" >"$out/demo.log" 2>&1 &
demo=$!
sleep 4

if [ -n "${MOLF_NO_DRIVER:-}" ]; then
  echo "-- no driver: measuring with accessibility switched off --"
  sleep "${MOLF_WAIT:-16}"
elif [ -n "${MOLF_LIVE:-}" ]; then
  echo "-- live tests --"
  "$here/target/release/molf-a11y-driver" --on >/dev/null
  sleep 1
  # One window, tests one after another: each of them resets the layout first.
  cargo test -p molf-live --release -- --ignored --test-threads=1 --nocapture || true
elif [ -n "${MOLF_SCENARIO:-}" ]; then
  echo "-- scenario --"
  "$here/target/release/molf-scenario" || true
else
  echo "-- driver --"
  "$here/target/release/molf-a11y-driver" "$@" || true
fi

if [ -n "${MOLF_SHOT:-}" ]; then
  echo "-- screenshot --"
  start=$(date +%s%N)
  import -display "$display" -window root "$out/shot.png"
  echo "taken in $(( ($(date +%s%N) - start) / 1000000 )) ms: $(stat -c%s "$out/shot.png") Б"
fi

wait "$demo" 2>/dev/null || true
echo "-- what the window said --"
cat "$out/demo.log"
if [ -f "$out/tree.json" ]; then
  echo "-- in-process dump: $(stat -c%s "$out/tree.json") B --"
fi
