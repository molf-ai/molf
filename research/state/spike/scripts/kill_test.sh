#!/usr/bin/env bash
# kill -9 test: start writer, kill it at a random moment, check the store.
# wlog lines: "S <gen>" right before store.write, "D <gen>" right after.
set -u
B="$(cd "$(dirname "$0")/.." && pwd)"
T="$B/target/release"
N="${2:-100}"
v="$1"
out="$B/results/kill_$v.psv"
: > "$out"
for i in $(seq 1 "$N"); do
  d=$(mktemp -d "$B/data/kill-$v.XXXXXX")
  "$T/$v" writer "$d" >/dev/null 2>&1 &
  pid=$!
  s=$(awk -v s="$RANDOM$i" 'BEGIN{srand(s); printf "%.3f", 0.05+rand()*0.25}')
  sleep "$s"
  kill -9 "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
  res=$("$T/$v" check "$d" 2>&1 | tr '\n' ' ')
  lastS=$(awk '/^S /{g=$2} END{print g+0}' "$d/wlog" 2>/dev/null)
  lastD=$(awk '/^D /{g=$2} END{print g+0}' "$d/wlog" 2>/dev/null)
  echo "$i|$res|$lastD|$lastS" >> "$out"
  rm -rf "$d"
done
echo "done $v -> $out"
