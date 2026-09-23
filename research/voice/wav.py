#!/usr/bin/env python3
"""Wrap raw s16le mono PCM into a WAV: the 44-byte header the Rust side writes."""
import struct, sys
raw = open(sys.argv[1], "rb").read()
rate = int(sys.argv[3]) if len(sys.argv) > 3 else 16000
hdr = b"RIFF" + struct.pack("<I", 36 + len(raw)) + b"WAVE" + b"fmt " + struct.pack("<IHHIIHH", 16, 1, 1, rate, rate * 2, 2, 16) + b"data" + struct.pack("<I", len(raw))
open(sys.argv[2], "wb").write(hdr + raw)
