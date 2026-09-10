#!/usr/bin/env bash
set -euo pipefail
lab_root="$(cd "$(dirname "$0")/.." && pwd)"
lab_demo="$(mktemp -d /tmp/molf-plugin-ui.XXXXXX)"
mkdir -p "$lab_root/evidence"
echo "$lab_demo" > "$lab_root/evidence/demo-path"
export DISPLAY=:96 WAYLAND_DISPLAY= MOLF_LAB_DEMO="$lab_demo"
Xvfb "$DISPLAY" -screen 0 2480x980x24 > "$lab_demo/display.log" 2>&1 &
display_pid=$!
cleanup() {
    if [ -n "${window_pid:-}" ]; then kill "$window_pid" 2>/dev/null || true; fi
    XDG_RUNTIME_DIR="$lab_demo/runtime" "$lab_root/spike/target/release/molf" stop >/dev/null 2>&1 || true
    kill "$display_pid" 2>/dev/null || true
}
trap cleanup EXIT
sleep 1
bash "$lab_root/scripts/demo.sh" --fresh > "$lab_demo/window.log" 2>&1 &
window_pid=$!
for _ in $(seq 1 60); do
    if [ "$(xdotool search --name '^molf' 2>/dev/null | wc -l)" -ge 2 ]; then break; fi
    if ! kill -0 "$window_pid" 2>/dev/null; then cat "$lab_demo/window.log"; exit 1; fi
    sleep 0.25
done
mapfile -t windows < <(xdotool search --name '^molf')
if [ "${#windows[@]}" -ne 2 ]; then cat "$lab_demo/window.log"; exit 1; fi
xdotool windowmove "${windows[0]}" 0 0 windowsize "${windows[0]}" 1220 940
xdotool windowmove "${windows[1]}" 1240 0 windowsize "${windows[1]}" 1220 940
sleep 3
import -window root "$lab_root/evidence/01-two-windows.png"
echo "Two native windows: ${windows[*]}"
echo "UI fixture: $lab_demo"
"$lab_root/spike/target/release/lab-probe" "$lab_demo/runtime/molf-plugin-lab/daemon.sock" "$lab_demo/repos/aurora" | tee "$lab_root/evidence/transport.txt"
xdotool mousemove 508 644 click 1
xdotool mousemove 338 644 click 1
xdotool mousemove 1650 644 click 1
sleep 1
import -window root "$lab_root/evidence/03-running.png"
xdotool windowfocus "${windows[0]}" mousemove 993 219 click 1
sleep 0.4
xdotool mousemove 1030 179 click 1 type --delay 12 "Commit from Aurora"
xdotool mousemove 1066 219 click 1
sleep 0.2
xdotool mousemove 1030 179 click 1 key ctrl+a
xdotool type --delay 12 "Next Aurora draft"
sleep 2.5
test "$(git -C "$lab_demo/repos/aurora" log -1 --format=%s)" = 'Commit from Aurora'
test "$(git -C "$lab_demo/repos/borealis" rev-list --count HEAD)" = 1
import -window root "$lab_root/evidence/04-draft-after-commit.png"
xdotool mousemove 508 644 click 1
sleep 1.3
xdotool mousemove 365 795 click 1
sleep 0.8
import -window root "$lab_root/evidence/05-live-terminal.png"
xdotool mousemove 345 894 click 1
sleep 0.4
import -window root "$lab_root/evidence/06-crash.png"
xdotool mousemove 430 894 click 1
sleep 0.5
import -window root "$lab_root/evidence/07-reloaded.png"
xdotool mousemove 508 644 click 1
sleep 1.2
import -window root "$lab_root/evidence/08-before-close.png"
kill "$window_pid"
wait "$window_pid" 2>/dev/null || true
sleep 0.3
bash "$lab_root/scripts/demo.sh" > "$lab_demo/reopened.log" 2>&1 &
window_pid=$!
sleep 2
test "$(xdotool search --name '^molf' | wc -l)" -eq 2
import -window root "$lab_root/evidence/09-reopened.png"
echo "UI acceptance completed. Review screenshots 04–09 for draft, terminal, reload and surviving job."
sleep "${MOLF_LAB_HOLD_SECONDS:-2}"
