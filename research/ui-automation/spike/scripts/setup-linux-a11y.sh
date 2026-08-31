#!/usr/bin/env bash
# The Linux accessibility environment, in one source-able place — the shape
# xa11y uses for its own tests. Sourced, not executed: the caller keeps the
# daemons and the exported readiness flag.
#
# Nothing here is molf-specific. On Linux an application is invisible to any
# outside tool until this exists.

atspi_libexec="${MOLF_ATSPI_LIBEXEC:-/usr/libexec}"

# A virtual display, so the window neither appears on screen nor steals focus,
# and so this works where there is no screen at all.
export DISPLAY="${MOLF_DISPLAY:-:99}"
export WAYLAND_DISPLAY=
Xvfb "$DISPLAY" -screen 0 1280x1024x24 -ac >/tmp/molf-xvfb.log 2>&1 &
sleep 1

"$atspi_libexec/at-spi-bus-launcher" --launch-immediately >/dev/null 2>&1 &
sleep 1
"$atspi_libexec/at-spi2-registryd" >/dev/null 2>&1 &
sleep 1

# AccessKit builds its tree only while assistive technology is attached, and
# these two flags are what "attached" means on this platform.
for flag in IsEnabled ScreenReaderEnabled; do
  dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus \
    org.freedesktop.DBus.Properties.Set \
    string:org.a11y.Status "string:$flag" variant:boolean:true >/dev/null 2>&1 || true
done

# The tests refuse to run without this: a missing environment should say so,
# not time out on D-Bus.
export MOLF_A11Y_READY=1
