"""Check staging a reviewed snapshot without replacing a newer worktree file."""
import subprocess
import tempfile
from pathlib import Path

with tempfile.TemporaryDirectory(prefix="molf-stage-snapshot-") as directory:
    root = Path(directory)
    def git(*args, data=None, check=True):
        return subprocess.run(["git", "-C", directory, *args], input=data,
                              capture_output=True, check=check)
    git("init", "-q")
    file = root / "a.txt"
    file.write_bytes(b"base\n")
    git("add", "--", "a.txt")
    git("-c", "user.name=Review Fixture", "-c", "user.email=fixture@example.invalid",
        "commit", "-qm", "base")
    file.write_bytes(b"reviewed\n")
    patch = git("diff", "--no-ext-diff", "--no-textconv", "--binary", "--", "a.txt").stdout
    file.write_bytes(b"newer\n")
    git("apply", "--cached", "--", "-", data=patch)
    staged = git("show", ":a.txt").stdout
    print("Index is reviewed snapshot:", staged == b"reviewed\n")
    print("Newer working file preserved:", file.read_bytes() == b"newer\n")
    second = git("apply", "--cached", "--", "-", data=patch, check=False)
    print("Same patch against changed index rejected:", second.returncode != 0)
    assert staged == b"reviewed\n" and file.read_bytes() == b"newer\n"
    assert second.returncode != 0
print("This checks one text-file mechanism, not a complete concurrent staging transaction.")
