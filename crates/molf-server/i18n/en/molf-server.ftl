# What molf-server says to a person on the command line. The daemon itself
# says nothing to anyone: it answers in codes (L3).

server-unknown-command = Unknown command: { $command }. The commands are daemon, proxy, status, stop, pair, devices, ctl, hook and version.
server-no-command = molf-server is started by molf. The commands are daemon, proxy, status, stop, pair, devices, ctl, hook and version.
server-revoke-alone = --revoke goes with devices.
server-unknown-option = Unknown option: { $option }
server-missing-value = { $option } needs a value.

## The daemon from a terminal (TR8)

cli-daemon-not-running = The daemon is not running.
cli-daemon-running = { $count ->
    [one] The daemon is running with { $count } session.
   *[other] The daemon is running with { $count } sessions.
}
cli-daemon-stopped = The daemon has stopped.
cli-daemon-no-answer = The daemon is running but did not answer.
cli-daemon-not-stopped = The daemon did not stop in time.
cli-daemon-not-started = The daemon could not be started: { $error }
cli-daemon-other-not-stopped = The daemon of another build did not stop: { $error }
cli-daemon-cancelled = Gave up waiting for the daemon.
cli-daemon-gave-up = { $seconds ->
    [one] No daemon stayed up for { $seconds } second.
   *[other] No daemon stayed up for { $seconds } seconds.
}
cli-daemon-gone = The connection to the daemon was lost.
cli-daemon-other-build-running = { $count ->
    [one] A daemon of another build ({ $build }) is running here with { $count } session, and this molf-server cannot talk to it. "molf-server stop" stops it, and the session with it.
   *[other] A daemon of another build ({ $build }) is running here with { $count } sessions, and this molf-server cannot talk to it. "molf-server stop" stops it, and every session in it.
}
cli-daemon-other-build = A daemon of another build ({ $build }) is running here, and this molf-server cannot talk to it. "molf-server stop" stops it, and every session in it.
cli-daemon-other-build-running-molf = { $count ->
    [one] A daemon of another build ({ $build }) is running here with { $count } session, and this molf cannot talk to it. "molf --stop" stops it, and the session with it.
   *[other] A daemon of another build ({ $build }) is running here with { $count } sessions, and this molf cannot talk to it. "molf --stop" stops it, and every session in it.
}
cli-daemon-other-build-molf = A daemon of another build ({ $build }) is running here, and this molf cannot talk to it. "molf --stop" stops it, and every session in it.

## Pairing a phone from the terminal (MB4)

cli-pair-scan = Scan this code with molf on your phone, or open the link there.
cli-pair-this-host = This host: { $name }, fingerprint { $fingerprint }, at { $addrs }.
cli-pair-waiting = Waiting for the phone. The code works once and expires in { $minutes } minutes; Ctrl+C gives up.
cli-pair-paired = Paired.
cli-pair-failed = Pairing failed: the phone sent a wrong secret. Pair again for a new code.
cli-pair-expired = The code expired before a phone used it.
cli-pair-net-disabled = The network is off. Set "net": {"{"} "enabled": true {"}"} in { $path } and name the interfaces to listen on.
cli-pair-no-address = None of the interfaces named in net.listen has an address right now, so there is nothing to put into the code.
cli-pair-error = Pairing could not be opened: { $error }
cli-devices-none = No paired phones.
cli-device-line = { $name } — { $fingerprint }
cli-device-revoked = Revoked { $name } ({ $fingerprint }).
cli-device-not-found = No paired phone matches { $fingerprint }.
device-dates-seen = paired { $paired }, last seen { $seen }
device-dates-never-seen = paired { $paired }, not seen since pairing

## The daemon for scripts: molf-server ctl

ctl-usage =
    Usage: molf-server ctl COMMAND [OPTIONS] [--json]

    Commands:
      sessions                          the sessions, their folders, branches and agents
      screen ID [--lines N]             the text on a session's screen, its last N lines
      send ID [--text TEXT] [--type] [--no-enter] [--delay-ms MS]
                                        paste TEXT ("-" reads standard input), or type it as keys with --type, then press Enter
      send ID --queue --text TEXT        queue TEXT for the agent's next idle turn and print its queue ID
      new --cwd DIR [--name NAME] [--command CMD]
                                        start a session in DIR and type CMD into it
      wait ID [--until idle|working] [--timeout SECONDS] [--quiet-ms MS]
                                        wait until the session's agent is idle, or working
      last-message ID [--transcript FILE] [--wait SECONDS]
                                        what Claude Code in the session said last; out of its turn, the answer
                                        to the last prompt, waited for up to SECONDS (5) to reach the transcript
      kill ID                           end a session
      worktree new --repo DIR --branch NAME [--base REF] [--name NAME] [--command CMD]
                                        add a git worktree beside the repository, start a session in it
      transcribe FILE [--prepare]       a recording into text by the daemon's dictation ("-" reads standard input);
                                        --prepare loads the model first and says where it runs

    ID is a session's id as "sessions" lists it, or a beginning of it no other id shares.
    With --json every command prints one JSON object, failures included.
    Exit codes: 0 done; 1 not yet (a wait that timed out, no message or no answer yet); 2 a mistake or no daemon; 3 no such session.
ctl-unknown-command = Unknown ctl command: { $command }. "molf-server ctl help" lists them.
ctl-missing-id = Which session? Give its id.
ctl-missing-option = { $option } is required.
ctl-bad-number = { $option } takes a number, not { $value }.
ctl-bad-until = --until takes idle or working, not { $value }.
ctl-extra-argument = Unexpected argument: { $argument }
ctl-no-session = No session matches { $id }.
ctl-ambiguous = More than one session begins with { $id }.
ctl-session-gone = Session { $id } has ended.
ctl-input-rejected = The session did not take the input: { $error }
ctl-daemon-refused = The daemon refused: { $error }
ctl-stdin-unreadable = Standard input could not be read: { $error }
ctl-not-a-folder = { $path } is not a folder.
ctl-no-transcript = No Claude Code transcript was found for session { $id }.
ctl-transcript-unreadable = The transcript { $path } could not be read: { $error }
ctl-no-message = The transcript { $path } has no assistant message yet.
ctl-no-answer = The agent of session { $id } has not answered its last prompt in { $path } yet.
ctl-worktree-exists = { $path } already exists.
ctl-git-failed = git failed: { $error }
ctl-not-a-repository = { $path } is not in a git repository.
ctl-bad-branch = “{ $branch }” is not a name git takes for a branch.
ctl-file-unreadable = { $path } could not be read: { $error }
ctl-voice-disabled = Dictation is off on this host: set “voice.enabled” to true in daemon.json.
ctl-voice-no-api-key = Dictation needs a Gemini API key: set “voice.gemini.api_key” in daemon.json, or GEMINI_API_KEY in the daemon’s environment.
ctl-voice-too-long = The recording is too long to send. Seven minutes is the most.
ctl-voice-unreachable = The speech service could not be reached: { $error }
ctl-voice-refused = The speech service refused ({ $status }): { $error }
ctl-voice-no-python = Python could not be started for the local recogniser ({ $command }): { $error }. Install Python 3, or name one in “voice.whisper.command” in daemon.json.
ctl-voice-no-whisper = { $command } has no faster-whisper ({ $error }). Install it with “{ $command } -m pip install faster-whisper”, or name another Python in “voice.whisper.command”.
ctl-voice-no-model = The whisper model { $model } could not be loaded: { $error }
ctl-voice-recogniser = The local recogniser failed: { $error }
