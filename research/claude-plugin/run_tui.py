"""Spike: run interactive claude in a PTY, optionally type a prompt, keep the screen."""
import os, pty, select, sys, time
argv, prompt, secs, screen = sys.argv[1].split(), os.environ.get("PROMPT"), float(sys.argv[2]), sys.argv[3]
pid, fd = pty.fork()
if pid == 0:
    os.execvp(argv[0], argv)
out, start, sent = b"", time.time(), False
while time.time() - start < secs:
    r, _, _ = select.select([fd], [], [], 0.2)
    if r:
        try: out += os.read(fd, 65536)
        except OSError: break
    if prompt and not sent and time.time() - start > 6:
        os.write(fd, prompt.encode()); time.sleep(0.5); os.write(fd, b"\r"); sent = True
open(screen, "wb").write(out)
os.kill(pid, 9)
