#!/usr/bin/env python3
"""Create disposable repositories without touching the user's project or Git identity."""
import os
from pathlib import Path
import subprocess
import sys

base = Path(sys.argv[1]).resolve()
base.mkdir(parents=True, exist_ok=True)
script = '''#!/bin/sh
set -eu
mode=${1:-check}
echo "Recipe: $mode | repository: $PWD"
if [ "$mode" = flood ]; then
    i=0
    while [ "$i" -lt 12000 ]; do
        echo "output line $i: bounded capture must keep draining stdout"
        echo "error line $i: bounded capture must keep draining stderr" >&2
        i=$((i + 1))
    done
    exit 0
fi
count=8
if [ "$mode" = slow ]; then count=24; fi
i=1
while [ "$i" -le "$count" ]; do
    echo "[$i/$count] checking module $i"
    sleep 0.35
    i=$((i + 1))
done
if [ "$mode" = fail ]; then echo "Fixture assertion failed: expected 42, received 41" >&2; exit 1; fi
echo 'All fixture checks passed'
'''
for name in ['aurora', 'borealis']:
    root = base / name
    if root.exists():
        raise SystemExit(f'Refusing to overwrite existing fixture: {root}')
    root.mkdir()
    def git(*args):
        subprocess.run(['git', '-C', str(root), *args], check=True, capture_output=True)
    git('init', '-q', '-b', 'main')
    git('config', 'user.name', 'Plugin Lab')
    git('config', 'user.email', 'plugin-lab@example.invalid')
    (root / 'checks.sh').write_text(script)
    (root / 'README.md').write_text(f'# {name}\n\nDisposable plugin fixture.\n')
    (root / 'module.txt').write_text('version one\n')
    git('add', '.')
    git('commit', '-qm', 'Initial fixture')
    (root / 'module.txt').write_text(f'version two from {name}\n')
    (root / 'new file.txt').write_text('A filename containing spaces.\n')
    hook = root / '.git' / 'hooks' / 'pre-commit'
    hook.write_text('#!/bin/sh\n# Make a context switch during commit reproducible.\nsleep 2\n')
    hook.chmod(0o755)
print(base)
