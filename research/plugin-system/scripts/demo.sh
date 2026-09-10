#!/usr/bin/env bash
set -euo pipefail
lab_root="$(cd "$(dirname "$0")/.." && pwd)"
lab_demo="${MOLF_LAB_DEMO:-$(mktemp -d /tmp/molf-plugin-demo.XXXXXX)}"
mkdir -p "$lab_demo"
# macOS resolves /tmp to /private/tmp in foreground process metadata. Keep the
# launch roots identical so restoring the second window does not duplicate it.
lab_demo="$(cd "$lab_demo" && pwd -P)"
mkdir -p "$lab_demo/runtime/molf-plugin-lab" "$lab_demo/config" "$lab_demo/state"
chmod 700 "$lab_demo/runtime"
if [ ! -d "$lab_demo/repos" ]; then python3 "$lab_root/scripts/fixtures.py" "$lab_demo/repos"; fi
export XDG_RUNTIME_DIR="$lab_demo/runtime"
export MOLF_LAB_PLUGINS="$lab_root/plugins/dist"
export MOLF_LAB_SECOND_ROOT="$lab_demo/repos/borealis"
echo "Demo directory: $lab_demo"
echo "Reopen with: MOLF_LAB_DEMO=$lab_demo bash scripts/demo.sh"
echo "Stop daemon with: XDG_RUNTIME_DIR=$lab_demo/runtime spike/target/release/molf stop"
exec "$lab_root/spike/target/release/molf-window" --cwd "$lab_demo/repos/aurora" --state-dir "$lab_demo/state" --config-dir "$lab_demo/config" "$@"
