"""A stand-in for faster-whisper that the tests run transcribe.py against:
the real helper and the real protocol, with answers made from the
recording's bytes instead of a model.

    SAY:<text>   heard as <text>
    ECHO:<text>  heard as "<text> | <language> | <prompt> | <hotwords>"
    FAIL         a recording PyAV cannot read
    CRASH        the process dies mid-recording, as out of GPU memory
    HANG         no answer
    anything else (the helper's second of silence): nothing heard

Model "missing" cannot be downloaded; the GPU always fails, as it does on
a machine without CUDA's libraries.
"""

import os
import sys
import time

__version__ = "0.0-stub"


class Segment:
    def __init__(self, text):
        self.text = text


class Info:
    def __init__(self, language, duration):
        self.language = language
        self.language_probability = 0.99
        self.duration = duration


class WhisperModel:
    def __init__(self, name, device="auto", compute_type="default", **_):
        # What a library prints must not reach the protocol.
        print("stub: loading", name, "on", device)
        if name == "missing":
            raise RuntimeError(f"Repository Not Found for url: https://huggingface.co/Systran/faster-whisper-{name}")
        if device == "cuda":
            raise RuntimeError("CUDA failed with error no CUDA-capable device is detected")
        self.name = name

    def transcribe(self, audio, language=None, initial_prompt=None, hotwords=None, **_):
        data = audio.read()
        if data.startswith(b"CRASH"):
            sys.stderr.write("RuntimeError: CUDA failed with error out of memory\n")
            sys.stderr.flush()
            os._exit(3)
        if data.startswith(b"HANG"):
            time.sleep(60)
        if data.startswith(b"FAIL"):
            raise ValueError("Invalid data found when processing input")
        info = Info(language or "en", len(data) / 32000)
        if data.startswith(b"SAY:"):
            return iter([Segment(" " + data[4:].decode() + " ")]), info
        if data.startswith(b"ECHO:"):
            text = " | ".join([data[5:].decode(), language or "auto", initial_prompt or "-", hotwords or "-"])
            return iter([Segment(text)]), info
        return iter([]), info
