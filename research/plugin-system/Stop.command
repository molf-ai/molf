#!/bin/bash
set -euo pipefail
lab_root="$(cd "$(dirname "$0")" && pwd)"
export MOLF_LAB_DEMO="${MOLF_LAB_DEMO:-/tmp/molf-plugin-demo-$(id -u)}"
export XDG_RUNTIME_DIR="$MOLF_LAB_DEMO/runtime"
"$lab_root/spike/target/release/molf" stop
