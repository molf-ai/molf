#!/usr/bin/env bash
# kill -9 with a wider window, and the question the fast test cannot ask:
# not "did the file survive" but "how much of the user's work is missing".
#
# The writer logs its own progress ("M <gen>" every 20 mutations); the store
# logs writes ("S"/"D"). The gap between the last M and the last D is the loss.
set -u
B="$(cd "$(dirname "$0")/.." && pwd)"
T="$B/target/release"
N="${2:-30}"
v="$1"
out="$B/results/kill_slow_$v.psv"
: > "$out"
for i in $(seq 1 "$N"); do
  d=$(mktemp -d "$B/data/kill-slow-$v.XXXXXX")
  "$T/$v" writer "$d" >/dev/null 2>&1 &
  pid=$!
  s=$(awk -v s="$RANDOM$i" 'BEGIN{srand(s); printf "%.3f", 0.5+rand()*2.5}')
  sleep "$s"
  kill -9 "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
  res=$("$T/$v" check "$d" 2>&1 | tr '\n' ' ')
  lastD=$(awk '/^D /{g=$2} END{print g+0}' "$d/wlog" 2>/dev/null)
  lastM=$(awk '/^M /{g=$2} END{print g+0}' "$d/mlog" 2>/dev/null)
  echo "$i|$res|$lastD|$lastM|$s" >> "$out"
  rm -rf "$d"
done
echo "done $v -> $out"
