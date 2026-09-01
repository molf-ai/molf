#!/usr/bin/env bash
# Runs the whole matrix and appends one JSON line per run to results.jsonl.
# Every measurement is repeated REPS times; summarize.py takes the median,
# because a single run of a 32 MB corpus is at the mercy of the scheduler.
#
#   ./make_corpus.sh && REPS=3 ./run_bench.sh && python3 summarize.py
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
bin="$here/bench/target/release/engine-bench"
corpus="$here/corpus"
out="$here/results.jsonl"
reps="${REPS:-3}"
engines="${ENGINES:-alac ghost avt}"

: > "$out"

run() {
    for _ in $(seq "$reps"); do
        "$bin" "$@" >> "$out"
    done
}

# A scrolling corpus small enough that what it measures is the cost of the
# session itself, not of its contents.
printf 'hello world\n%.0s' $(seq 70) > "$corpus/scroll70.vt"

for engine in $engines; do
    # Throughput on four corpora with very different shapes.
    run feed --engine "$engine" --corpus "$corpus/plain.vt"    --cols 120 --rows 40 --scrollback 10000
    run feed --engine "$engine" --corpus "$corpus/color.vt"    --cols 120 --rows 40 --scrollback 10000
    run feed --engine "$engine" --corpus "$corpus/tui_btop.vt" --cols 200 --rows 50 --scrollback 10000 --repeat 40
    run feed --engine "$engine" --corpus "$corpus/ref_vim_24bitcolors_bce.vt" --cols 120 --rows 40 --scrollback 10000 --repeat 30
    run feed --engine "$engine" --corpus "$corpus/ref_tmux_htop.vt" --cols 120 --rows 40 --scrollback 10000 --repeat 200

    # Chunk size: a pty read is 1–64 KB, and an engine behind FFI pays per call.
    for chunk in 1024 4096 65536; do
        run feed --engine "$engine" --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback 10000 --chunk "$chunk"
    done

    # Memory: a long-lived session, then many of them in one process.
    run feed --engine "$engine" --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback 100000
    run sessions --engine "$engine" --corpus "$corpus/scroll70.vt" --cols 120 --rows 40 --scrollback 10000 --count 20
    run sessions --engine "$engine" --corpus "$corpus/scroll70.vt" --cols 200 --rows 50 --scrollback 10000 --count 20
    run sessions --engine "$engine" --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback 10000 --count 20
    run sessions --engine "$engine" --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback 100000 --count 5

    # Reflow: shrink to a phone-sized width and back, with history loaded.
    run resize --engine "$engine" --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback 10000 --to-cols 40
    run resize --engine "$engine" --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback 100000 --to-cols 40
done

# Snapshots: what it costs to hand a session to disk or to another process.
# alacritty is measured in both encodings so the comparison against ghostty's
# binary format is not a comparison of encodings.
for sb in 10000 100000; do
    run snapshot --engine alac  --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback "$sb" --format json
    run snapshot --engine alac  --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback "$sb" --format binary
    run snapshot --engine ghost --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback "$sb"
done

# Compressed history is ghostty-only; kept out of the runs above so those stay
# comparable.
run feed --engine ghost --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback 100000 --compress
run sessions --engine ghost --corpus "$corpus/color.vt" --cols 120 --rows 40 --scrollback 100000 --count 5 --compress

wc -l "$out"
