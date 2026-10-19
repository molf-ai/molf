#!/usr/bin/env python3
"""flof's local speech recogniser: faster-whisper behind a pipe (D385).

The daemon writes this file into its state directory and runs it with the
Python named by `voice.whisper.command` in daemon.json. One process serves
many recordings: the model is loaded once, so a voice note costs the
transcription and not the load. The daemon ends it after a while of
nothing to do, and starts it again when it dies.

The protocol is lines of JSON, UTF-8, one object per line.

    argv   --model NAME --device auto|cuda|cpu --compute-type auto|float16|int8|...

    out    {"ready": {"model", "device", "compute_type", "seconds", "fallback"}}
           once the model is loaded and has run once; or
           {"fatal": {"kind", "message"}} and the process exits. `kind` is
           "no_faster_whisper" (the package does not import) or "no_model"
           (the model could not be downloaded or loaded).

    in     {"id": 7, "bytes": N, "language": "ru"|null, "prompt": "..."|null,
            "hotwords": "..."|null}
           followed by N bytes of audio: a file in any container PyAV reads
           (the window sends WAV, 16 kHz mono s16).
    out    {"id": 7, "audio_seconds": 4.2} once the file is read and before
           it is decoded: how long it is, which the daemon waits by;
    out    {"id": 7, "text": "...", "language": "ru", "probability": 0.98,
            "audio_seconds": 4.2, "seconds": 0.7}
           or {"id": 7, "error": "..."}: this recording failed, the next
           one may not.

    End of input is the end of the process.

Nothing else is written to the protocol's output: standard output is moved
to standard error before anything is imported, so whatever a library prints
there ends up in the daemon's log instead of in the middle of a reply.

The transcription settings are NeuroSima's, which has run them on Russian
voice notes with English technical words for months: VAD on, beam 5, no
conditioning on the previous window (one bad window otherwise snowballs into
repetition and language switching), and silences of two seconds and more
skipped, where whisper likes to invent text.
"""

import io
import json
import os
import re
import sys
import time
import wave

# Set by the first start once it has put the CUDA libraries on the library
# path, so that the second start does not do it again.
REEXEC = "MOLF_WHISPER_LIBRARIES"


def cuda_libraries():
    """The CUDA libraries pip installs as wheels (nvidia-cublas-cu12,
    nvidia-cudnn-cu12) live in site-packages/nvidia/*/lib, where the dynamic
    linker does not look. CTranslate2 opens them by name on the first
    computation on the GPU."""
    if not sys.platform.startswith("linux"):
        return []
    found = []
    for base in sys.path:
        nvidia = os.path.join(base, "nvidia")
        if os.path.basename(base) not in ("site-packages", "dist-packages") or not os.path.isdir(nvidia):
            continue
        for name in sorted(os.listdir(nvidia)):
            lib = os.path.join(nvidia, name, "lib")
            if os.path.isdir(lib):
                found.append(lib)
    return found


def with_cuda_libraries():
    """Starts this process again with those libraries on LD_LIBRARY_PATH: the
    linker reads the variable once, at the start, so setting it later does
    nothing for this process."""
    present = [p for p in os.environ.get("LD_LIBRARY_PATH", "").split(":") if p]
    missing = [lib for lib in cuda_libraries() if lib not in present]
    if not missing or os.environ.get(REEXEC) or not sys.executable:
        return
    os.environ["LD_LIBRARY_PATH"] = ":".join(missing + present)
    os.environ[REEXEC] = "1"
    argv = list(getattr(sys, "orig_argv", None) or [sys.executable, *sys.argv])
    os.execv(sys.executable, argv)


def protocol_output():
    """The protocol's own descriptor, and standard output pointed at
    standard error for everybody else."""
    fd = os.dup(1)
    os.dup2(2, 1)
    sys.stdout = sys.stderr
    return os.fdopen(fd, "w", encoding="utf-8", buffering=1)


OUT = None


def say(message):
    OUT.write(json.dumps(message, ensure_ascii=False) + "\n")
    OUT.flush()


def fatal(kind, message):
    say({"fatal": {"kind": kind, "message": message}})
    sys.exit(1)


def arguments(argv):
    options = {"--model": "large-v3-turbo", "--device": "auto", "--compute-type": "auto"}
    rest = list(argv)
    while rest:
        flag = rest.pop(0)
        if flag not in options or not rest:
            fatal("bad_arguments", "unknown or incomplete argument: " + flag)
        options[flag] = rest.pop(0)
    return options["--model"], options["--device"], options["--compute-type"]


def silence(seconds=1.0, rate=16000):
    """A second of nothing as a WAV: what the model runs once at load, so
    that a GPU that cannot compute says so now and the first recording does
    not pay for the warm-up of its kernels."""
    data = io.BytesIO()
    with wave.open(data, "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(rate)
        out.writeframes(b"\0\0" * int(seconds * rate))
    data.seek(0)
    return data


def candidates(device, compute_type):
    """Where to try to load the model, in order. "auto" is the GPU when
    CTranslate2 sees one, then the processor; float16 on the GPU and int8 on
    the processor, as NeuroSima runs it."""
    if device == "auto":
        try:
            import ctranslate2

            cuda = ctranslate2.get_cuda_device_count() > 0
        except Exception:  # noqa: BLE001 - no CUDA is an answer, not an error
            cuda = False
        devices = ["cuda", "cpu"] if cuda else ["cpu"]
    else:
        devices = [device]
    return [(d, compute_type if compute_type != "auto" else ("float16" if d == "cuda" else "int8")) for d in devices]


def cpu_threads():
    """CTranslate2 takes four threads of the processor unless told; a host
    that computes on its processor has more, and speech is faster on its
    physical cores than on four. Hyper-threads add little to matrix work,
    so half of what the system counts, never under four. OMP_NUM_THREADS,
    when the person set it, is theirs: 0 leaves the choice to it."""
    if os.environ.get("OMP_NUM_THREADS"):
        return 0
    try:
        count = len(os.sched_getaffinity(0))
    except (AttributeError, OSError):
        count = os.cpu_count() or 4
    return max(4, count // 2)


def load(WhisperModel, name, device, compute_type):
    """The model on the first place that loads it and runs it once."""
    failures = []
    for where, compute in candidates(device, compute_type):
        started = time.monotonic()
        try:
            if where == "cpu":
                model = WhisperModel(name, device=where, compute_type=compute, cpu_threads=cpu_threads())
            else:
                model = WhisperModel(name, device=where, compute_type=compute)
            segments, _ = model.transcribe(silence(), language="en", beam_size=1, vad_filter=False)
            for _ in segments:
                pass
        except Exception as error:  # noqa: BLE001 - every failure is reported
            sys.stderr.write(f"whisper: {name} on {where} ({compute}) failed: {error}\n")
            failures.append((where, str(error)))
            continue
        return model, {
            "model": name,
            "device": where,
            "compute_type": compute,
            "seconds": round(time.monotonic() - started, 3),
            "fallback": said(failures),
        }
    fatal("no_model", said(failures) or "nowhere to load it")


def said(failures):
    """What failed where, once when every place said the same: a model
    name that does not exist is not news twice."""
    if len({message for _, message in failures}) == 1:
        return failures[0][1]
    return "; ".join(f"{where}: {message}" for where, message in failures) or None


# Whisper sometimes gets stuck inside one window and says the same clause
# again and again. Runs of three and more of a clause of ten characters and
# more become one; short repeats are left, people do say "ну, ну".
LOOP = re.compile(r"\b(\w[\w'’ -]{8,}?\w)([,;:]?\s+\1\b){2,}", re.IGNORECASE)

# What whisper says for noise it was trained to caption, most of all at the
# end of a recording: whole segments only, never a part of one.
GHOSTS = {
    "продолжение следует",
    "субтитры сделал dimatorzok",
    "субтитры создавал dimatorzok",
    "редактор субтитров а.синецкая корректор а.егорова",
    "thank you for watching",
    "thanks for watching",
}

# The same in English after speech in another language: a Russian voice
# note that ends in "Thank you" did not say it (heard on opolelink at the
# end of a minute of Russian). In English it may have been said, and stays.
FOREIGN_GHOSTS = {"thank you", "thank you very much", "thank you so much"}


def ghost(part, language):
    said = part.lower().strip(" .!…")
    return said in GHOSTS or (language != "en" and said in FOREIGN_GHOSTS)


def clean(text):
    previous = None
    while previous != text:
        previous = text
        text = LOOP.sub(r"\1", text)
    text = text.strip()
    if text.lower().strip(" .!…") in GHOSTS:
        return ""
    return text


def transcribe(model, audio, job):
    """The segments, still to be decoded, and what is known before: the
    length, the language. faster-whisper reads the file, runs the VAD and
    finds the language here; the decoding happens as the segments are read.
    """
    options = {
        "language": job.get("language") or None,
        "initial_prompt": job.get("prompt") or None,
        "vad_filter": True,
        "beam_size": 5,
        # Every faster-whisper has it, and without it one bad window
        # snowballs into repetition: never dropped.
        "condition_on_previous_text": False,
    }
    # faster-whisper 1.0 and later. hallucination_silence_threshold needs
    # the word timestamps, and they cost time without it.
    newer = {"word_timestamps": True, "hallucination_silence_threshold": 2.0}
    if job.get("hotwords"):
        newer["hotwords"] = job["hotwords"]
    try:
        return model.transcribe(audio, **options, **newer)
    except TypeError as error:
        # An older faster-whisper knows fewer of them; the prompt still
        # reaches the model.
        sys.stderr.write(f"whisper: this faster-whisper takes fewer options ({error})\n")
        audio.seek(0)
        return model.transcribe(audio, **options)


def heard(segments, language):
    """The text of the segments, without the ones that are captions of
    silence: the decoding happens here."""
    parts = (segment.text.strip() for segment in segments)
    return clean(" ".join(part for part in parts if part and not ghost(part, language)))


def seconds_of(info):
    return round(float(getattr(info, "duration", 0.0) or 0.0), 3)


def read_exactly(stream, count):
    chunks = []
    while count > 0:
        chunk = stream.read(count)
        if not chunk:
            return None
        chunks.append(chunk)
        count -= len(chunk)
    return b"".join(chunks)


def serve(model):
    stdin = sys.stdin.buffer
    while True:
        header = stdin.readline()
        if not header:
            return 0
        try:
            job = json.loads(header)
            size = int(job.get("bytes", 0))
        except (ValueError, AttributeError, TypeError) as error:
            # Out of step with the daemon: nothing after this can be read.
            fatal("bad_arguments", f"unreadable request: {error}")
        audio = read_exactly(stdin, size)
        if audio is None:
            return 0
        started = time.monotonic()
        try:
            segments, info = transcribe(model, io.BytesIO(audio), job)
            say({"id": job.get("id"), "audio_seconds": seconds_of(info)})
            text = heard(segments, getattr(info, "language", None))
        except Exception as error:  # noqa: BLE001 - one recording, not the worker
            say({"id": job.get("id"), "error": f"{type(error).__name__}: {error}"})
            continue
        say(
            {
                "id": job.get("id"),
                "text": text,
                "language": getattr(info, "language", None),
                "probability": round(float(getattr(info, "language_probability", 0.0) or 0.0), 3),
                "audio_seconds": seconds_of(info),
                "seconds": round(time.monotonic() - started, 3),
            }
        )


def main():
    global OUT
    with_cuda_libraries()
    OUT = protocol_output()
    name, device, compute_type = arguments(sys.argv[1:])
    try:
        from faster_whisper import WhisperModel
    except Exception as error:  # noqa: BLE001 - a broken install is as missing
        fatal("no_faster_whisper", f"{type(error).__name__}: {error}")
    model, ready = load(WhisperModel, name, device, compute_type)
    say({"ready": ready})
    return serve(model)


if __name__ == "__main__":
    sys.exit(main())
