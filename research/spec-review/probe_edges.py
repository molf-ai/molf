"""Probe selected specification assumptions using disposable local fixtures."""

import json
import shlex
import subprocess
import tempfile
from pathlib import Path


def run(argv, cwd=None):
    return subprocess.run(argv, cwd=cwd, capture_output=True, text=True, check=False)


with tempfile.TemporaryDirectory(prefix="molf-spec-edges-") as temporary:
    root = Path(temporary)
    repo = root / "repo"
    repo.mkdir()

    def git(*args):
        return run(["git", "-C", str(repo), *args])

    assert git("init", "-q").returncode == 0
    names = ["a.txt", "b.txt", ":(glob)*.txt"]
    for name in names:
        (repo / name).write_text("example\n")
    assert git("add", "--", names[2]).returncode == 0
    selected = git("diff", "--cached", "--name-only", "-z").stdout.split("\0")[:-1]
    print("Git version:", git("--version").stdout.strip())
    print("Selected one path; staged:", json.dumps(selected))
    unstage = git("reset", "-q", "--", "a.txt")
    print("Unstage on unborn branch exit:", unstage.returncode)
    assert git("rm", "--cached", "-r", "-q", "--", ".").returncode == 0
    assert git("--literal-pathspecs", "add", "--", names[2]).returncode == 0
    selected = git("diff", "--cached", "--name-only", "-z").stdout.split("\0")[:-1]
    print("Literal pathspec mode staged:", json.dumps(selected))

    directory = root / "molf tools"
    directory.mkdir()
    hook = directory / "molf-hook"
    hook.write_text("#!/bin/sh\nexit 0\n")
    hook.chmod(0o755)
    bare = run(["sh", "-c", f"{hook} Stop"])
    quoted = run(["sh", "-c", f"{shlex.quote(str(hook))} Stop"])
    print("Hook path containing space, bare/quoted exit:", bare.returncode, quoted.returncode)

print("Review fixtures were temporary; no product or user repository was modified.")
