#!/usr/bin/env python3
"""Collapses results.jsonl into the tables that go into measurements.md.

Median, not mean: one run in five hits a scheduler hiccup and the mean then
reports the hiccup rather than the engine.
"""
import collections
import json
import os
import statistics

HERE = os.path.dirname(os.path.abspath(__file__))
ROWS = [json.loads(line) for line in open(os.path.join(HERE, "results.jsonl"))]

ORDER = {"alac": 0, "ghost": 1, "avt": 2}


def grouped(cmd, key):
    out = collections.defaultdict(list)
    for r in ROWS:
        if r["cmd"] == cmd:
            out[key(r)].append(r)
    return out


def med(rows, field):
    values = [r[field] for r in rows if field in r]
    return statistics.median(values) if values else float("nan")


def name(path_bytes, repeat):
    mb = path_bytes / 1e6
    return f"{mb:.2f} MB" + (f" x{repeat}" if repeat > 1 else "")


print("== throughput (median of repeats, MB/s) ==")
groups = grouped("feed", lambda r: (r["corpus_bytes"], r["repeat"], r["chunk"], r["scrollback"], r["compress_ms"] > 0))
for key in sorted(groups, key=lambda k: (k[0], k[1], k[2], k[3])):
    rows = groups[key]
    by_engine = collections.defaultdict(list)
    for r in rows:
        by_engine[r["engine"]].append(r)
    parts = []
    for engine in sorted(by_engine, key=lambda e: ORDER.get(e, 9)):
        rs = by_engine[engine]
        parts.append(f"{engine}={med(rs, 'mb_per_s'):7.1f}")
    corpus_bytes, repeat, chunk, scrollback, compressed = key
    tag = " +compress" if compressed else ""
    print(f"  {name(corpus_bytes, repeat):>16}  chunk={chunk:<6} sb={scrollback:<7}{tag:10} " + "  ".join(parts))

print()
print("== memory of the fed terminal (RSS delta, KB) ==")
for key in sorted(groups, key=lambda k: (k[0], k[3])):
    rows = groups[key]
    if key[2] != 65536:
        continue
    by_engine = collections.defaultdict(list)
    for r in rows:
        by_engine[r["engine"]].append(r)
    parts = []
    for engine in sorted(by_engine, key=lambda e: ORDER.get(e, 9)):
        rs = by_engine[engine]
        extra = ""
        if key[4]:
            extra = f" -> {med(rs, 'rss_compressed_kb') - med(rs, 'rss_before_kb'):.0f} compressed"
        parts.append(f"{engine}={med(rs, 'grid_kb'):>8.0f}{extra}")
    print(f"  {name(key[0], key[1]):>16}  sb={key[3]:<7} " + "  ".join(parts))

print()
print("== N sessions in one process (KB per session) ==")
groups = grouped("sessions", lambda r: (r["corpus_bytes"], r["count"], r["scrollback"], r["compress_ms"] > 0))
for key in sorted(groups, key=lambda k: (k[0], k[2], k[1])):
    rows = groups[key]
    by_engine = collections.defaultdict(list)
    for r in rows:
        by_engine[r["engine"]].append(r)
    parts = []
    for engine in sorted(by_engine, key=lambda e: ORDER.get(e, 9)):
        rs = by_engine[engine]
        value = med(rs, "per_session_compressed_kb") if key[3] else med(rs, "per_session_kb")
        parts.append(f"{engine}={value:>9.0f}")
    tag = " compressed" if key[3] else ""
    print(f"  corpus={key[0]/1e6:6.2f} MB  n={key[1]:<3} sb={key[2]:<7}{tag:12} " + "  ".join(parts))

print()
print("== reflow 120 -> 40 columns and back (ms) ==")
groups = grouped("resize", lambda r: (r["scrollback"], r["to_cols"]))
for key in sorted(groups):
    rows = groups[key]
    by_engine = collections.defaultdict(list)
    for r in rows:
        by_engine[r["engine"]].append(r)
    parts = []
    for engine in sorted(by_engine, key=lambda e: ORDER.get(e, 9)):
        rs = by_engine[engine]
        parts.append(f"{engine}: shrink={med(rs, 'shrink_ms'):7.1f} grow={med(rs, 'grow_ms'):6.1f}")
    print(f"  sb={key[0]:<7} " + "   ".join(parts))

print()
print("== snapshot ==")
groups = grouped("snapshot", lambda r: (r["engine"], r.get("format", "-"), r["scrollback"]))
for key in sorted(groups, key=lambda k: (k[2], ORDER.get(k[0], 9), k[1])):
    rows = groups[key]
    print(
        f"  {key[0]:6} {key[1]:7} sb={key[2]:<7} rows={rows[0]['rows']:<7}"
        f" bytes={med(rows, 'snapshot_bytes')/1e6:9.2f} MB  encode={med(rows, 'encode_ms'):8.1f} ms"
        f"  decode={med(rows, 'decode_ms'):8.1f} ms  restored_rows={rows[0]['restored_rows']}"
    )
