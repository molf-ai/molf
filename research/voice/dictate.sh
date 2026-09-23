#!/usr/bin/env sh
# Record the microphone until Ctrl-C (or for $1 seconds), wrap the raw PCM into
# a WAV and send it to Gemini. The same three steps molf does, as a shell line.
#
#   GEMINI_API_KEY=... ./dictate.sh [seconds] [transcribe.py options...]
set -eu
here=$(dirname "$0")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
seconds=${1:-0}
[ $# -gt 0 ] && shift
if [ "$seconds" -gt 0 ]; then
  timeout "$seconds" pw-record --raw --rate 16000 --channels 1 --format s16 - > "$tmp/mic.raw" || true
else
  echo "recording… Ctrl-C to stop" >&2
  pw-record --raw --rate 16000 --channels 1 --format s16 - > "$tmp/mic.raw" || true
fi
python3 "$here/wav.py" "$tmp/mic.raw" "$tmp/mic.wav"
python3 "$here/transcribe.py" "$tmp/mic.wav" "$@"
