#!/usr/bin/env bash
# Runs from wherever the spike lives — the numbers must be repeatable from the
# repository, not from the scratch directory they were first taken in.
B="$(cd "$(dirname "$0")" && pwd)"
OUT=$B/build_results.txt
: > $OUT
for c in base ri18n embed ftmpl; do
  cd $B/size/$c
  echo "=== $c ===" >> $OUT
  crates=$(cargo tree -e normal --prefix none 2>/dev/null | sort -u | wc -l)
  lines=$(cargo tree -e normal 2>/dev/null | wc -l)
  echo "cargo_tree_unique_crates: $crates (tree lines: $lines)" >> $OUT
  cargo clean >/dev/null 2>&1
  start=$(date +%s.%N)
  if cargo build --release > build.log 2>&1; then
    end=$(date +%s.%N)
    echo "build_seconds: $(echo "$end $start" | awk '{printf "%.1f", $1-$2}')" >> $OUT
    bin=$(ls target/release/ | grep -E "^$c$")
    echo "binary_bytes: $(stat -c %s target/release/$c)" >> $OUT
    grep Finished build.log >> $OUT
    ./target/release/$c >> $OUT 2>&1
  else
    echo "BUILD FAILED" >> $OUT
    tail -30 build.log >> $OUT
  fi
  echo >> $OUT
done
echo DONE >> $OUT
