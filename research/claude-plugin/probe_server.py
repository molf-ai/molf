"""Spike: a Unix-socket HTTP server that logs what the probe plugin posts.

Answers `/ask` with the word in ANSWER (allow, deny, or nothing)."""
import http.server, json, os, socketserver, sys, time

SOCK, LOG = sys.argv[1], sys.argv[2]
ANSWER = os.environ.get("ANSWER", "")
PUSH = os.environ.get("PUSH", "")
PUSH_AFTER = float(os.environ.get("PUSH_AFTER", "1e9"))
PUSHED = False
T0 = time.time()

class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        with open(LOG, "a") as f:
            f.write(json.dumps({"t": round(time.time(), 3), "path": self.path, "body": json.loads(body or b"null")}) + "\n")
        out = ANSWER.encode() if self.path == "/ask" else b"ok"
        if self.path == "/poll":
            # Hold the poll; hand out the queued prompt once, after PUSH_AFTER seconds.
            global PUSHED
            waited = 0
            while waited < 25 and not (not PUSHED and time.time() - T0 > PUSH_AFTER):
                time.sleep(0.25); waited += 0.25
            if not PUSHED and time.time() - T0 > PUSH_AFTER:
                PUSHED = True; out = PUSH.encode()
            else:
                out = b""
        self.send_response(200); self.send_header("content-length", str(len(out))); self.end_headers(); self.wfile.write(out)
    def log_message(self, *a): pass
    def address_string(self): return "unix"

class S(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

if os.path.exists(SOCK): os.unlink(SOCK)
S(SOCK, H).serve_forever()
