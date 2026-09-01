#!/usr/bin/env bash
# Which keys are already spoken for inside a terminal — measured, not assumed.
#
# "The terminal wants every key" is the standard argument, and it is usually
# made without numbers. readline, tmux and vim all publish their bindings, so
# the overlap with any proposed default keymap can simply be counted.
set -uo pipefail

out="${1:-/tmp/molf-keys}"
mkdir -p "$out"

# readline: what a bare shell prompt eats. Single-level bindings only —
# "\C-x\C-g" is a chord and belongs to the shell's own prefix, not to a key.
bash -c 'bind -p' 2>/dev/null \
  | sed -nE 's/^"\\C-(.)": .*/ctrl-\1/p' | sort -u > "$out/readline.txt"

# tmux: the root table is what reaches the pane without the prefix.
tmux -f /dev/null list-keys -T root 2>/dev/null \
  | awk '{print $4}' | sed -nE 's/^C-(.+)$/ctrl-\1/p' | sort -u > "$out/tmux-root.txt"
tmux -f /dev/null list-keys -T prefix 2>/dev/null | awk '{print $4}' | sort -u > "$out/tmux-prefix.txt"

# vim: its built-in CTRL commands are documented rather than queryable, so the
# list comes from the runtime shipped on this machine.
runtime=$(vim --clean -es -c 'redir! > /tmp/molf-vimruntime | echo $VIMRUNTIME | redir END' -c 'qa!' 2>/dev/null; cat /tmp/molf-vimruntime 2>/dev/null | tr -d '\n')
if [ -f "$runtime/doc/index.txt" ]; then
  grep -oE 'CTRL-[A-Za-z]' "$runtime/doc/index.txt" \
    | sed -E 's/^CTRL-(.)/ctrl-\1/' | tr 'A-Z' 'a-z' | sort -u > "$out/vim.txt"
else
  : > "$out/vim.txt"
fi

for file in readline tmux-root tmux-prefix vim; do
  printf '%-14s %s\n' "$file" "$(wc -l < "$out/$file.txt")"
done
