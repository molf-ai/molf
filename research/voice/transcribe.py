#!/usr/bin/env python3
"""Send an audio file to Gemini's transcription model and print the text.

Stdlib only, so it mirrors what the Rust side has to do: read bytes, base64,
one POST, pick output_text out of the reply.

usage: GEMINI_API_KEY=... transcribe.py FILE [--mime audio/wav] [--lang ru-RU,en-US]
       [--mode smart|verbatim] [--vocab word,word] [--model gemini-3.5-transcribe]
"""
import argparse, base64, json, os, sys, time, urllib.request, urllib.error

p = argparse.ArgumentParser()
p.add_argument("file")
p.add_argument("--mime", default="audio/wav")
p.add_argument("--lang", default="")
p.add_argument("--mode", default="smart")
p.add_argument("--vocab", default="")
p.add_argument("--model", default="gemini-3.5-transcribe")
p.add_argument("--raw", action="store_true", help="print the whole reply")
a = p.parse_args()

key = os.environ.get("GEMINI_API_KEY")
if not key:
    sys.exit("GEMINI_API_KEY is not set")

audio = open(a.file, "rb").read()
config = {"mode": a.mode if a.mode == "smart" else {"type": "verbatim"}}
if a.lang:
    config["language_codes"] = a.lang.split(",")
if a.vocab:
    config["custom_vocabulary"] = a.vocab.split(",")
body = {
    "model": a.model,
    "input": [{"type": "audio", "data": base64.b64encode(audio).decode(), "mime_type": a.mime}],
    "generation_config": {"transcription_config": config},
}
req = urllib.request.Request(
    "https://generativelanguage.googleapis.com/v1beta/interactions",
    data=json.dumps(body).encode(),
    headers={"x-goog-api-key": key, "Content-Type": "application/json"},
)
t0 = time.monotonic()
try:
    with urllib.request.urlopen(req, timeout=120) as r:
        reply = json.load(r)
except urllib.error.HTTPError as e:
    print("HTTP", e.code, e.read().decode(), file=sys.stderr)
    sys.exit(1)
dt = time.monotonic() - t0
if a.raw:
    print(json.dumps(reply, indent=2, ensure_ascii=False))
print(f"[{len(audio)} bytes, {dt:.2f}s]", file=sys.stderr)
texts = [c.get("text", "") for s in reply.get("steps", []) if s.get("type") == "model_output" for c in s.get("content", []) if c.get("type") == "text"]
print(repr("".join(texts)))
