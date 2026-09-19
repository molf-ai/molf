#!/usr/bin/env python3
"""Run a private X11 fixture; no process or window on the real desktop is touched."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

binary = Path(sys.argv[1]).resolve()
output = Path(sys.argv[2] if len(sys.argv) > 2 else tempfile.mkdtemp(prefix="molf-files-live-"))
output.mkdir(parents=True, exist_ok=True)
fixture = output / "fixture"
fixture.mkdir(exist_ok=True)
(fixture / "nested").mkdir(exist_ok=True)
(fixture / "hello.txt").write_text("First document\nA read-only file opened from Files.\n")
(fixture / "nested" / "second.txt").write_text("Nested document\n")
read_fd, write_fd = os.pipe()
children = []
try:
    display = subprocess.Popen(["Xvfb", "-displayfd", str(write_fd), "-screen", "0", "1280x900x24"], pass_fds=[write_fd], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    children.append(display)
    os.close(write_fd)
    with os.fdopen(read_fd) as stream:
        display_id = stream.readline().strip()
    assert display_id, "Xvfb did not allocate a display"
    env = dict(os.environ, DISPLAY=":" + display_id, WAYLAND_DISPLAY="", MOLF_QUIT_MS="25000", MOLF_TEST_SHELL="1", MOLF_STATE_FILE=str(output / "windows.json"), MOLF_PROBE_STATE=str(output / "state.json"))
    with (output / "window.log").open("w") as log:
        app = subprocess.Popen([str(binary), str(fixture)], env=env, stdout=log, stderr=log)
        children.append(app)
        def wait_state(predicate):
            deadline = time.monotonic() + 8
            state = None
            while time.monotonic() < deadline:
                assert app.poll() is None, "window exited; inspect window.log"
                try:
                    state = json.loads((output / "state.json").read_text())
                    if predicate(state):
                        time.sleep(.15)
                        return state
                except (OSError, ValueError): pass
                time.sleep(.05)
            raise AssertionError("state did not converge: " + repr(state))
        def command(*args):
            return subprocess.check_output(["xdotool", *map(str, args)], env=env, text=True).strip()
        def click(x,y):
            command("mousemove", "--window", window, x,y)
            command("click", 1)
        def shot(name):
            subprocess.run(["import", "-window", "root", str(output / name)], env=env, check=True)
        wait_state(lambda s: s["rows"] == ["nested", "hello.txt"] and not s["loading"])
        window = command("search", "--pid", app.pid).splitlines()[0]
        command("windowfocus", window)
        shot("01-tree.png")
        click(85,189)
        wait_state(lambda s: len(s["documents"]) == 1 and s["documents"][0]["text"].startswith("First document"))
        shot("02-file.png")
        click(85,189)
        wait_state(lambda s: len(s["documents"]) == 1)
        click(480,200)
        command("type", "--delay", 10, "MUST_NOT_EDIT")
        time.sleep(.2)
        assert json.loads((output / "state.json").read_text())["documents"][0]["text"] == "First document\nA read-only file opened from Files.\n"
        click(1130,58)
        wait_state(lambda s: not s["files_visible"])
        (fixture / "replacement").write_text("Second version after atomic save\n")
        (fixture / "replacement").replace(fixture / "hello.txt")
        wait_state(lambda s: s["documents"][0]["text"].startswith("Second version"))
        shot("03-hidden-reload.png")
        click(1130,58)
        wait_state(lambda s: s["files_visible"] and not s["loading"])
        click(85,165)
        wait_state(lambda s: "second.txt" in s["rows"])
        command("key", "Down", "Up", "Right", "Left", "Right", "Return")
        wait_state(lambda s: len(s["documents"]) == 2 and any(d["text"].startswith("Nested document") for d in s["documents"]))
        shot("04-keyboard-nested.png")
        click(1130,98)
        wait_state(lambda s: len(s["documents"]) == 3 and all(not d["loading"] for d in s["documents"]))
        shot("05-split.png")
        click(480,730)
        command("type", "--delay", 15, "printf 'TERMINAL_OK\\n'")
        command("key", "Return")
        wait_state(lambda s: any(line.strip() == "TERMINAL_OK" for line in s["terminal"]))
        time.sleep(.4)
        persisted = (output / "windows.json").read_text()
        assert "Second version" not in persisted and "TERMINAL_OK" not in persisted
        app.kill(); app.wait()
        (fixture / "nested" / "second.txt").unlink()
        app = subprocess.Popen([str(binary)], env=env, stdout=log, stderr=log)
        children.append(app)
        wait_state(lambda s: len(s["documents"]) == 3 and any(d["error"] == "Missing" for d in s["documents"]))
        shot("06-restored-missing.png")
        print(json.dumps({"output":str(output),"checks":["tree", "file", "repeat-open", "read-only", "hidden-reload", "keyboard-nested", "split", "terminal", "metadata-only", "kill-restore-missing"]}), flush=True)

finally:
    if "app" in globals() and app.poll() is None and "shot" in globals():
        shot("final.png")
    for child in reversed(children):
        if child.poll() is None:
            child.terminate()
            try: child.wait(timeout=3)
            except subprocess.TimeoutExpired: child.kill(); child.wait()
