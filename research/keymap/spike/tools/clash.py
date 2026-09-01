#!/usr/bin/env python3
"""How many keys a proposed default keymap takes away from the terminal.

Feed it the lists produced by `occupied.sh`. The point is to compare policies —
"the application binds plain ctrl keys", "the application only claims
ctrl-shift", "the application hides behind a prefix" — with a number instead of
an opinion.
"""
import string
import sys

out = sys.argv[1] if len(sys.argv) > 1 else "/tmp/molf-keys"
read = lambda name: set(open(f"{out}/{name}.txt").read().split())

readline, vim = read("readline"), read("vim")
letters = {f"ctrl-{c}" for c in string.ascii_lowercase}
taken = (readline | vim) & letters

print(f"ctrl+буква: всего {len(letters)}, "
      f"занято readline {len(readline & letters)}, vim {len(vim & letters)}, "
      f"объединение {len(taken)}, свободно {len(letters - taken)}")

# Eight window commands, the same set in three policies.
commands = ["t", "w", "p", "n", "right", "down", "tab", "k"]
policies = {
    "A · обычные ctrl (Zed, VSCode)": [f"ctrl-{key}" for key in commands],
    "B · зона приложения ctrl-shift": [f"ctrl-shift-{key}" for key in commands],
    "C · префикс ctrl-b (tmux, herdr)": [f"ctrl-b {key}" for key in commands],
}

print()
for name, keys in policies.items():
    first = {key.split()[0] for key in keys}
    clash = sorted(first & taken)
    print(f"{name}: отнимает у терминала {len(clash)} клавиш "
          f"из {len(first)} нажимаемых — {', '.join(clash) if clash else 'ни одной'}")
