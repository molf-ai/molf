# What molf-server says to a person on the command line. The daemon itself
# says nothing to anyone: it answers in codes (L3).

server-unknown-command = Unknown command: { $command }. The commands are daemon, proxy, status, stop, restart, pair, devices and version.
server-no-command = molf-server is started by molf. The commands are daemon, proxy, status, stop, restart, pair, devices and version.
server-revoke-alone = --revoke goes with devices.
server-unknown-option = Unknown option: { $option }
server-missing-value = { $option } needs a value.

## The daemon from a terminal (TR8)

cli-daemon-not-running = The daemon is not running.
cli-daemon-running = { $count ->
    [one] The daemon is running with { $count } session.
   *[other] The daemon is running with { $count } sessions.
}
cli-daemon-starting = { $count ->
    [0] The daemon is starting.
    [one] The daemon is starting; { $count } session is waiting for it.
   *[other] The daemon is starting; { $count } sessions are waiting for it.
}
cli-daemon-stopped = The daemon has stopped.
cli-restarted = Restarted; sessions kept running.
cli-restart-other-first = A daemon of another build ({ $build }) started before this one; restarting it with this build.
cli-restart-other-build = The daemon was restarted, but a daemon of another build ({ $build }) took its place. Sessions kept running.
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

## What the daemon writes on a screen, for every client alike

terminal-history-lost = Earlier output could not be restored.

## What the system's keyring shows of molf (plan restore.md)

# The item that holds the key the sessions' recent output is encrypted with.
restore-keyring-item = molf: key for recent terminal output
# A keyring Unlock… creates when the system has none yet.
restore-keyring-name = Default keyring
