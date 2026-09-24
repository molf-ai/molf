#!/usr/bin/env python3
"""Runs the real Codex TUI in a pty and records every terminal title it sets.

Usage: capture.py WORKDIR OUT.jsonl [PROMPT]

Answers the terminal queries a TUI waits on (cursor position, colours), so
Codex starts as it would in a real terminal. Prints nothing of the screen;
the titles and the moments they came are what the spike is about.
"""
import json, os, pty, re, select, signal, struct, sys, termios, fcntl, time

workdir, out = sys.argv[1], sys.argv[2]
prompt = sys.argv[3] if len(sys.argv) > 3 else "Reply with the single word ok."
codex = os.environ.get("CODEX_BIN", "codex")
# Extra arguments, separated by \x1f (unit separator) so a TOML value may hold spaces.

pid, fd = pty.fork()
if pid == 0:
    os.chdir(workdir)
    os.environ["TERM"] = "xterm-256color"
    extra = os.environ.get("CODEX_ARGS", "").split("\x1f") if os.environ.get("CODEX_ARGS") else []
    os.execvp(codex, [codex, *extra])
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))

titles, start, buf = [], time.time(), b""
osc_title = re.compile(rb"\x1b\][02];(.*?)(?:\x07|\x1b\\)", re.S)
screen_tail = b""

def pump(seconds):
    global buf, screen_tail
    end = time.time() + seconds
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.1)
        if not r:
            continue
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            return False
        buf += chunk
        screen_tail = (screen_tail + chunk)[-20000:]
        # Queries a TUI blocks on.
        if b"\x1b[6n" in chunk:
            os.write(fd, b"\x1b[1;1R")
        if b"\x1b]10;?" in chunk:
            os.write(fd, b"\x1b]10;rgb:cccc/cccc/cccc\x1b\\")
        if b"\x1b]11;?" in chunk:
            os.write(fd, b"\x1b]11;rgb:1111/1111/1111\x1b\\")
        if b"\x1b[c" in chunk:
            os.write(fd, b"\x1b[?62;22c")
        for m in osc_title.finditer(buf):
            titles.append({"t": round(time.time() - start, 2), "title": m.group(1).decode(errors="replace")})
        buf = buf[buf.rfind(b"\x1b]") :] if osc_title.search(buf) is None and b"\x1b]" in buf else b""
    return True

def text():
    plain = re.sub(rb"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)", b"", screen_tail)
    return plain.decode(errors="replace")

pump(8)
# The folder trust question, if it is asked: the first choice trusts it.
if "trust" in text().lower():
    os.write(fd, b"\r")
    pump(4)
os.write(fd, prompt.encode())
pump(1)
os.write(fd, b"\r")
pump(60)
os.write(fd, b"\x03")
pump(1)
os.write(fd, b"\x03")
pump(3)
try:
    os.kill(pid, signal.SIGTERM)
except ProcessLookupError:
    pass

with open(out, "w") as f:
    for entry in titles:
        f.write(json.dumps(entry, ensure_ascii=False) + "\n")
with open(out + ".screen.txt", "w") as f:
    f.write(text())
print(f"{len(titles)} titles -> {out}")
