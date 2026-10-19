"""A stand-in for faster-whisper that the tests run transcribe.py against:
the real helper and the real protocol, with answers made from the
recording's bytes instead of a model.

    SAY:<text>   heard as <text>
    SEGS:<a>|<b> heard as the segments <a> and <b>
    ECHO:<text>  heard as "<text> | <language> | <prompt> | <hotwords>"
    OPTS         heard as the names of the options it was given, and
                 condition_on_previous_text's value
    SLOW:<a>:<s> <a> seconds long, and <s> seconds to decode
    NOISE        200 KB of lines on standard error that are not UTF-8,
                 then heard as "noise"
    FAIL         a recording PyAV cannot read
    CRASH        the process dies mid-recording, as out of GPU memory,
                 with a warning of Python's after its last words
    HANG         no answer; its process number on standard error
    anything else (the helper's second of silence): nothing heard

Model "missing" cannot be downloaded, "stalled" never finishes loading,
and "old" is a faster-whisper from before 1.0, without hotwords and
hallucination_silence_threshold. The GPU always fails, as it does on a
machine without CUDA's libraries.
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
        if name == "stalled":
            time.sleep(600)
        if device == "cuda":
            raise RuntimeError("CUDA failed with error no CUDA-capable device is detected")
        self.name = name

    def transcribe(self, audio, language=None, initial_prompt=None, hotwords=None, **options):
        newer = {"hotwords", "hallucination_silence_threshold", "word_timestamps"}
        given = {"hotwords"} if hotwords is not None else set()
        if self.name == "old" and (given | set(options)) & newer:
            raise TypeError("transcribe() got an unexpected keyword argument 'hallucination_silence_threshold'")
        data = audio.read()
        if data.startswith(b"CRASH"):
            sys.stderr.write("RuntimeError: CUDA failed with error out of memory\n")
            sys.stderr.write(
                "/usr/lib/python3.12/multiprocessing/resource_tracker.py:254: UserWarning: resource_tracker: "
                "There appear to be 1 leaked semaphore objects to clean up at shutdown\n"
            )
            sys.stderr.write("  warnings.warn('resource_tracker: There appear to be %d '\n")
            sys.stderr.flush()
            os._exit(3)
        if data.startswith(b"HANG"):
            sys.stderr.write(f"stub: hanging as {os.getpid()}\n")
            sys.stderr.flush()
            time.sleep(60)
        if data.startswith(b"NOISE"):
            for _ in range(2000):
                sys.stderr.buffer.write(b"\xff\xfe not text " + b"\xc3" * 90 + b"\n")
            sys.stderr.flush()
            return iter([Segment("noise")]), Info(language or "en", 1.0)
        if data.startswith(b"OPTS"):
            names = sorted({"language", "initial_prompt"} | given | set(options))
            said = " ".join(names) + f" condition_on_previous_text={options.get('condition_on_previous_text')}"
            return iter([Segment(said)]), Info(language or "en", 1.0)
        if data.startswith(b"SLOW:"):
            length, pause = data[5:].decode().split(":")

            def slowly():
                time.sleep(float(pause))
                yield Segment("slow")

            return slowly(), Info(language or "en", float(length))
        if data.startswith(b"FAIL"):
            raise ValueError("Invalid data found when processing input")
        info = Info(language or "en", len(data) / 32000)
        if data.startswith(b"SEGS:"):
            return iter([Segment(" " + part) for part in data[5:].decode().split("|")]), info
        if data.startswith(b"SAY:"):
            return iter([Segment(" " + data[4:].decode() + " ")]), info
        if data.startswith(b"ECHO:"):
            text = " | ".join([data[5:].decode(), language or "auto", initial_prompt or "-", hotwords or "-"])
            return iter([Segment(text)]), info
        return iter([]), info
