#!/usr/bin/env python3
"""A Claude stand-in: real PTY, startup choices, hooks, and recorded input."""
import codecs
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import termios
import tty

if '--version' in sys.argv:
    print('2.1.305 (Claude Code)')
    sys.exit()
root = Path(__file__).parent.parent
reports = root / 'reports'
pid = os.getpid()
report = '\n'.join(['config=' + os.environ.get('CLAUDE_CONFIG_DIR', 'unset')]
                   + ['[' + arg + ']' for arg in sys.argv[1:]]) + '\n'
(reports / f'.run-{pid}').write_text(report)
(reports / f'.run-{pid}').rename(reports / f'run-{pid}')
resuming = '--resume' in sys.argv
if not resuming:
    while True:
        signal.pause()

config = Path(os.environ.get('CLAUDE_CONFIG_DIR', str(root / 'home/.claude')))
conversation = sys.argv[sys.argv.index('--resume') + 1]
settings = json.loads(Path(sys.argv[sys.argv.index('--settings') + 1]).read_text())
mode_file = reports / 'mode'
mode = mode_file.read_text() if mode_file.exists() else 'plain'


def hook(event, **payload):
    entry = settings['hooks'][event][0]['hooks'][0]
    subprocess.run([entry['command'], *entry['args']],
                   input=json.dumps(dict(session_id=conversation,
                                         transcript_path=str(config / 'projects/-project' / (conversation + '.jsonl')),
                                         **payload)).encode(),
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)


def draw(text):
    sys.stdout.write('\x1b[?25l\x1b[2J\x1b[H' + text)
    sys.stdout.flush()


original = termios.tcgetattr(0)
tty.setraw(0)


def stopped(*_):
    termios.tcsetattr(0, termios.TCSANOW, original)
    sys.exit()


signal.signal(signal.SIGTERM, stopped)
record = (reports / f'keys-{pid}').open('ab', buffering=0)


def read_key():
    data = os.read(0, 1)
    if data == b'\x1b':
        while select.select([0], [], [], 0.02)[0]:
            data += os.read(0, 1)
            if data.endswith((b'B', b'A', b'~')):
                break
    record.write(data)
    return data


def consent(title, yes):
    accepted = False
    while True:
        draw(title + '\r\n' + ('  ' if accepted else '❯ ') + 'No, exit\r\n'
             + ('❯ ' if accepted else '  ') + yes + '\r\nEnter to confirm · Esc to cancel')
        key = read_key()
        if key in (b'\x1b[B', b'\x1bOB'):
            accepted = True
        elif key == b'\r' and accepted:
            return
        else:
            (reports / 'unexpected-key').write_bytes(key)
            stopped()


if mode == 'consents':
    consent('Accessing workspace:\r\n' + os.getcwd()
            + '\r\nQuick safety check: Is this a project you created or one you trust?', 'Yes, I trust this folder')
    consent('WARNING: Claude Code running in Bypass Permissions mode', 'Yes, I accept')
elif mode == 'unknown':
    draw('Switch model?\r\n❯ Yes, switch to another model\r\nEnter to confirm · Esc to cancel')
    while True:
        read_key()

hook('SessionStart', source='resume')
rule = '─' * 70


def prompt(text=''):
    draw('Claude Code v2.1.305\r\n' + rule + '\r\n❯ ' + text + '\r\n' + rule)
    sys.stdout.write('\x1b[3;' + str(3 + len(text)) + 'H\x1b[?25h\x1b[?2004h')
    sys.stdout.flush()


prompt()
text = ''
decoder = codecs.getincrementaldecoder('utf-8')()
while True:
    key = read_key()
    if key == b'\x1b[200~':
        continue
    if key == b'\x1b[201~':
        prompt(text)
    elif key == b'\r':
        with (reports / 'submitted').open('a') as out:
            out.write(text + '\n')
        hook('UserPromptSubmit', prompt=text)
        draw('Working…')
        text = ''
    else:
        text += decoder.decode(key)
