#!/usr/bin/env python3
"""Disposable Git timing and Linux notification probes; no product UI."""

import ctypes
import json
import os
import platform
import resource
import statistics
import struct
import subprocess
import tempfile
import time
from pathlib import Path


def git(root, *args):
    env = {**os.environ, "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"}
    return subprocess.run(
        ["git", "-C", str(root), *args], env=env, check=True, capture_output=True
    ).stdout


def init(root):
    root.mkdir()
    git(root, "init", "-q")
    git(root, "config", "user.name", "Probe")
    git(root, "config", "user.email", "probe@example.invalid")
    git(root, "config", "commit.gpgsign", "false")
    git(root, "config", "core.fsmonitor", "false")
    git(root, "config", "core.untrackedCache", "false")
    # Automatic maintenance would contaminate the timing and outlive cleanup.
    git(root, "config", "gc.auto", "0")
    git(root, "config", "maintenance.auto", "false")


def status(root):
    return git(root, "--no-optional-locks", "status", "--porcelain=v1", "-z", "-b", "-uall")


def bench(root):
    status(root)
    durations = []
    cpu = []
    for _ in range(15):
        before = resource.getrusage(resource.RUSAGE_CHILDREN)
        start = time.perf_counter()
        result = status(root)
        durations.append((time.perf_counter() - start) * 1000)
        after = resource.getrusage(resource.RUSAGE_CHILDREN)
        cpu.append((after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime) * 1000)
    return {
        "wall_median_ms": round(statistics.median(durations), 3),
        "wall_max_ms": round(max(durations), 3),
        "child_cpu_median_ms": round(statistics.median(cpu), 3),
        "stdout_bytes": len(result),
        "samples_ms": [round(x, 3) for x in durations],
    }


class Inotify:
    def __init__(self):
        self.lib = ctypes.CDLL(None, use_errno=True)
        self.fd = self.lib.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
        if self.fd < 0:
            raise OSError(ctypes.get_errno())

    def watch(self, path):
        # Reads must not feed back into the observer.
        mask = 0x2 | 0x4 | 0x8 | 0x40 | 0x80 | 0x100 | 0x200 | 0x400 | 0x800
        wd = self.lib.inotify_add_watch(self.fd, os.fsencode(path), mask)
        if wd < 0:
            raise OSError(ctypes.get_errno(), str(path))
        return wd

    def drain(self):
        result = []
        while True:
            try:
                data = os.read(self.fd, 1024 * 1024)
            except BlockingIOError:
                return result
            offset = 0
            while offset < len(data):
                wd, mask, cookie, length = struct.unpack_from("iIII", data, offset)
                name = data[offset + 16:offset + 16 + length].split(b"\0")[0]
                result.append({"wd": wd, "mask": hex(mask), "name": os.fsdecode(name)})
                offset += 16 + length

    def close(self):
        os.close(self.fd)


def notification_probe(root):
    init(root)
    nested = root / "nested"
    nested.mkdir()
    target = nested / "a.txt"
    target.write_text("base\n")
    git(root, "add", ".")
    git(root, "commit", "-qm", "Baseline")
    watch = Inotify()
    ids = {"root": watch.watch(root), "git": watch.watch(root / ".git"),
           "parent": watch.watch(nested), "file": watch.watch(target)}
    target.write_text("first\n")
    before = status(root)
    first_events = watch.drain()
    target.write_text("second\n")
    after = status(root)
    second_events = watch.drain()
    temporary = nested / "replacement.tmp"
    temporary.write_text("atomic\n")
    temporary.replace(target)
    atomic_events = watch.drain()
    target.write_text("after atomic\n")
    post_atomic_events = watch.drain()

    # A clean file with a changed timestamp can make ordinary status rewrite index.
    git(root, "add", ".")
    git(root, "commit", "-qm", "New baseline")
    old = target.stat()
    os.utime(target, ns=(old.st_atime_ns, old.st_mtime_ns - 2_000_000_000))
    watch.drain()
    index = root / ".git/index"
    index_before = index.stat().st_mtime_ns
    status(root)
    no_locks_events = watch.drain()
    index_after_no_locks = index.stat().st_mtime_ns
    git(root, "status", "--porcelain=v1", "-z")
    ordinary_events = watch.drain()
    index_after_ordinary = index.stat().st_mtime_ns
    watch.close()
    assert before == after
    assert not any(event["wd"] in (ids["root"], ids["git"]) for event in first_events)
    assert any(event["wd"] == ids["parent"] for event in post_atomic_events)
    assert not any(event["wd"] == ids["file"] for event in post_atomic_events)
    assert index_before == index_after_no_locks
    return {
        "watch_ids": ids,
        "two_different_contents_same_status": before == after,
        "first_write": first_events, "second_write": second_events,
        "atomic_replace": atomic_events, "write_after_replace": post_atomic_events,
        "no_optional_locks_events": no_locks_events, "ordinary_status_events": ordinary_events,
        "index_changed_by_no_optional_locks": index_before != index_after_no_locks,
        "index_changed_by_ordinary_status": index_after_no_locks != index_after_ordinary,
    }


def main():
    output = {"platform": platform.platform(), "python": platform.python_version(),
              "git": subprocess.check_output(["git", "--version"], text=True).strip(),
              "cpu": next(line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines() if line.startswith("model name")),
              "timings": {}}
    with tempfile.TemporaryDirectory(prefix="molf-git-observation-") as temporary:
        base = Path(temporary)
        output["filesystem"] = subprocess.check_output(["stat", "-f", "-c", "%T", temporary], text=True).strip()
        output["notifications"] = notification_probe(base / "events")
        for count in (1000, 10000, 50000):
            root = base / str(count)
            init(root)
            for i in range(count):
                path = root / f"d{i // 50:04d}" / f"f{i:06d}.txt"
                path.parent.mkdir(exist_ok=True)
                path.write_text(f"base {i}\n")
            git(root, "add", ".")
            git(root, "commit", "-qm", "Baseline")
            cases = {"clean": bench(root)}
            (root / "d0000/f000000.txt").write_text("changed\n")
            cases["one_modified"] = bench(root)
            for i in range(1000):
                path = root / "new" / f"d{i // 50:04d}" / f"u{i}.txt"
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("untracked\n")
            cases["plus_1000_untracked"] = bench(root)
            watcher = Inotify()
            start = time.perf_counter()
            watches = 0
            for directory, dirs, _ in os.walk(root):
                if ".git" in dirs:
                    dirs.remove(".git")
                watcher.watch(directory)
                watches += 1
            cases["watch_setup"] = {"directories": watches, "wall_ms": round((time.perf_counter() - start) * 1000, 3)}
            watcher.close()
            output["timings"][str(count)] = cases
    print(json.dumps(output, indent=2))


if __name__ == "__main__":
    main()
