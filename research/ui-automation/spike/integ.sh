#!/usr/bin/env bash
# Integration test harness, following xa11y's own `scripts/run_integ_tests.sh`
# and `scripts/setup_linux_a11y.sh` step for step. Nothing here is ours: this
# is what the library expects its users to do on Linux.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"

# 1. A session bus of our own, so the live desktop takes no part.
if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
  exec dbus-run-session -- "$0" "$@"
fi

# 2. A virtual display.
display=":99"
Xvfb "$display" -screen 0 1280x1024x24 -ac >/tmp/xvfb-integ.log 2>&1 &
export DISPLAY="$display"
export WAYLAND_DISPLAY=
sleep 1

# 3. The accessibility bus and its registry.
"$MOLF_ATSPI_LIBEXEC/at-spi-bus-launcher" --launch-immediately >/dev/null 2>&1 &
sleep 1
"$MOLF_ATSPI_LIBEXEC/at-spi2-registryd" >/dev/null 2>&1 &
sleep 1

# 4. The status flags. AccessKit builds its tree only once these are set —
#    the same two calls xa11y's own harness makes.
dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus \
  org.freedesktop.DBus.Properties.Set \
  string:org.a11y.Status string:IsEnabled variant:boolean:true >/dev/null 2>&1 || true
dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus \
  org.freedesktop.DBus.Properties.Set \
  string:org.a11y.Status string:ScreenReaderEnabled variant:boolean:true >/dev/null 2>&1 || true

# 5. The application under test, then a moment for it to register.
MOLF_DEMO_QUIT_MS=120000 "$here/target/release/molf-a11y-demo" >/tmp/molf-integ.log 2>&1 &
app=$!
trap 'kill $app 2>/dev/null || true; jobs -p | xargs -r kill 2>/dev/null || true' EXIT
sleep 3

# 6. The tests themselves.
cargo test -p molf-live --release --test integ_test -- --ignored --test-threads=1 "$@"
