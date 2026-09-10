#!/bin/bash
set -euo pipefail
lab_root="$(cd "$(dirname "$0")" && pwd)"
export PATH="$HOME/.cargo/bin:/etc/profiles/per-user/$USER/bin:/run/current-system/sw/bin:/nix/var/nix/profiles/default/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
export MOLF_LAB_DEMO="${MOLF_LAB_DEMO:-/tmp/molf-plugin-demo-$(id -u)}"
cd "$lab_root"
if [ ! -x spike/target/release/molf-window ]; then
    nix develop . --command bash scripts/build-macos.sh
fi
bash scripts/demo.sh
