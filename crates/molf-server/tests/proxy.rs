//! `molf-server proxy`, driven the way a window drives it: its standard
//! streams are one end of a socket pair, the status line comes first, and
//! after it the window's protocol, unread by the proxy (D204, D206).
//!
//! `MOLF_TEST_SSH=host cargo test -p molf-server --test proxy -- --ignored`
//! runs the same against a real machine through `ssh`, with this build
//! copied to where a window expects it (spec/remote.md RM4, D212).

// Windows as a host a window reaches through `ssh` is later (spec/windows.md,
// "Не входит"): the proxy is driven here on Unix only.
#![cfg(unix)]

use std::{
    io::Read,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use molf_proto::{Call, CallResult, Encoding};

const SERVER: &str = env!("CARGO_BIN_EXE_molf-server");
const WAIT: Duration = Duration::from_secs(20);

struct Dirs {
    _temp: tempfile::TempDir,
    flags: Vec<String>,
    runtime: PathBuf,
}

/// Under `/tmp` whatever `TMPDIR` says: a socket path is capped near 108
/// bytes.
fn dirs() -> Dirs {
    molf_hold::built_for_tests();
    let temp = tempfile::Builder::new().prefix("molf-p").tempdir_in("/tmp").unwrap();
    let runtime = temp.path().join("r");
    let flags = vec![
        "--config-dir".into(),
        temp.path().join("c").display().to_string(),
        "--state-dir".into(),
        temp.path().join("s").display().to_string(),
        "--runtime-dir".into(),
        runtime.display().to_string(),
    ];
    Dirs { _temp: temp, flags, runtime }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = Command::new(SERVER).arg("stop").args(&self.flags).stdout(Stdio::null()).status();
    }
}

/// The record in the daemon's lock: its pid and its build (D242); the
/// protocol's fingerprint after them is left out.
fn record(dirs: &Dirs) -> (u32, String) {
    let text = std::fs::read_to_string(dirs.runtime.join("daemon.lock")).unwrap();
    let mut fields = text.split_whitespace();
    let pid = fields.next().expect("a whole record").parse().unwrap();
    (pid, fields.next().expect("a whole record").to_string())
}

/// The daemon `pid` written down as of `build` and protocol `wire`, as an
/// update leaves it.
fn pretend(dirs: &Dirs, pid: u32, build: &str, wire: &str) {
    std::fs::write(dirs.runtime.join("daemon.lock"), format!("{pid} {build} {wire} {SERVER}\n")).unwrap();
}

/// This build's protocol, as the window over there looks for it.
fn wire() -> String {
    let wire = String::from_utf8(Command::new(SERVER).arg("wire").output().unwrap().stdout).unwrap();
    wire.trim().to_string()
}

/// The proxy's status line, read a byte at a time: whatever follows it is
/// the protocol and must stay in the socket.
fn status(stream: &mut UnixStream) -> serde_json::Value {
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let mut line = Vec::new();
    let mut byte = [0u8];
    while stream.read_exact(&mut byte).is_ok() && byte[0] != b'\n' {
        line.push(byte[0]);
    }
    serde_json::from_slice(&line).unwrap_or_else(|_| panic!("not a status: {:?}", String::from_utf8_lossy(&line)))
}

fn proxy(command: &mut Command) -> (UnixStream, Child) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let child = command
        // A session bus with nobody on it: the person's own systemd would
        // tell the daemon's sessions of the person's desktop (D322).
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/molf-test-bus")
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(theirs.try_clone().unwrap())))
        .stdout(Stdio::from(std::os::fd::OwnedFd::from(theirs)))
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    (ours, child)
}

fn local(dirs: &Dirs, extra: &[&str]) -> (UnixStream, Child) {
    proxy(Command::new(SERVER).arg("proxy").args(extra).args(&dirs.flags))
}

/// Past the status line the stream is the daemon's, and the daemon serves
/// it as a window from another machine.
fn talk(stream: UnixStream) {
    let hello = molf_proto::ClientHello::new("test-proxy", molf_proto::Role::WindowAfar);
    let (framed, hello) = molf_client::over(stream, Encoding::MessagePack, hello).unwrap();
    let client = molf_client::Client::start(framed, hello, Box::new(|_| {})).unwrap();
    assert!(matches!(client.call_blocking(Call::ListSessions, WAIT), CallResult::Sessions { .. }));
    // A window afar never takes this machine's seat.
    assert!(matches!(client.call_blocking(Call::RegisterGui, WAIT), CallResult::Error(_)));
    client.close(Duration::from_millis(500));
}

#[test]
fn the_proxy_starts_the_daemon_and_then_is_a_pipe() {
    let dirs = dirs();
    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    let daemon = record(&dirs);
    talk(stream);
    let _ = child.wait();

    // The daemon outlives its proxy (DM1), and a second one joins it.
    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    assert_eq!(record(&dirs), daemon);
    talk(stream);
    let _ = child.wait();
}

/// D204: a daemon of another protocol is named, not spoken to; `--replace`
/// restarts it and starts this build's, the sessions kept (DM20).
#[test]
fn a_daemon_of_another_build_is_named_and_replaced_on_request() {
    let dirs = dirs();
    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    drop(stream);
    let _ = child.wait();
    let (pid, ours) = record(&dirs);
    pretend(&dirs, pid, "a1b2c3d", "other");

    let (mut stream, mut child) = local(&dirs, &[]);
    let answer = status(&mut stream);
    assert_eq!(answer["status"], "build_mismatch");
    assert_eq!(answer["daemon"], "a1b2c3d");
    assert_eq!(answer["proxy"], ours.as_str());
    let _ = child.wait();

    let (mut stream, mut child) = local(&dirs, &["--replace"]);
    assert_eq!(status(&mut stream)["status"], "ready");
    let (new, build) = record(&dirs);
    assert_ne!(new, pid, "a new daemon");
    assert_eq!(build, ours);
    talk(stream);
    let _ = child.wait();
}

/// DM4, PR16: SIGTERM — how a client of another build stops the daemon —
/// is an orderly stop: every client hears `ShuttingDown`, and its line
/// closes as intended, so a window does not start the daemon again.
#[test]
fn sigterm_is_an_orderly_stop() {
    let dirs = dirs();
    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    let (pid, _) = record(&dirs);
    let hello = molf_proto::ClientHello::new("test-proxy", molf_proto::Role::WindowAfar);
    let (framed, hello) = molf_client::over(stream, Encoding::MessagePack, hello).unwrap();
    let (heard, events) = std::sync::mpsc::channel();
    let client = molf_client::Client::start(
        framed,
        hello,
        Box::new(move |event| {
            let _ = heard.send(match event {
                molf_client::Event::Update(update) => format!("{:?}", *update),
                molf_client::Event::Closed { intended } => format!("closed intended={intended}"),
            });
        }),
    )
    .unwrap();
    assert!(matches!(client.call_blocking(Call::ListSessions, WAIT), CallResult::Sessions { .. }));
    // SAFETY: a plain syscall.
    assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) }, 0);
    let mut seen = Vec::new();
    while let Ok(event) = events.recv_timeout(WAIT) {
        let closed = event.starts_with("closed");
        seen.push(event);
        if closed {
            break;
        }
    }
    assert!(seen.iter().any(|e| e == "ShuttingDown"), "{seen:?}");
    assert_eq!(seen.last().map(String::as_str), Some("closed intended=true"), "{seen:?}");
    let _ = child.wait();
}

/// RM5: a daemon that dies at start is not started again for ever — the
/// lock stays free, and after its wait (ten seconds for a person, one here)
/// the proxy says `failed` with where the daemon's log is, and leaves.
#[test]
fn a_daemon_that_cannot_start_is_given_up() {
    let dirs = dirs();
    // The state directory is a file: the daemon cannot open its log and
    // leaves before it takes the lock.
    let state = PathBuf::from(&dirs.flags[3]);
    std::fs::write(&state, "not a directory").unwrap();
    let timing = molf_server::Timing { start: Duration::from_secs(1), ..Default::default() };
    let started = std::time::Instant::now();
    let (mut stream, mut child) =
        proxy(Command::new(SERVER).arg("proxy").args(&dirs.flags).env(molf_server::timing::ENV, timing.to_env()));
    let answer = status(&mut stream);
    assert_eq!(answer["status"], "failed", "{answer}");
    assert!(answer["log"].as_str().unwrap().contains("daemon.log"), "{answer}");
    assert!(started.elapsed() >= timing.start, "given up before its wait: {:?}", started.elapsed());
    assert!(started.elapsed() < WAIT, "given up, not waited for ever");
    assert_eq!(child.wait().unwrap().code(), Some(1));
}

/// RM5: the proxy has no terminal, so `ssh` going away sends it no signal;
/// its standard input closing while it waits for a daemon ends it.
#[test]
fn the_proxy_leaves_when_its_window_does() {
    let dirs = dirs();
    let state = PathBuf::from(&dirs.flags[3]);
    std::fs::write(&state, "not a directory").unwrap();
    let (stream, mut child) = local(&dirs, &[]);
    std::thread::sleep(Duration::from_millis(500));
    let left = std::time::Instant::now();
    drop(stream);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        assert!(std::time::Instant::now() < deadline, "the proxy outlived its window");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(code, Some(1));
    assert!(left.elapsed() < Duration::from_secs(5));
}

/// D286: a daemon of another build that speaks this protocol is joined —
/// a window of last week's build reaches a host updated since.
#[test]
fn a_daemon_of_another_build_and_this_protocol_is_joined() {
    let dirs = dirs();
    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    drop(stream);
    let _ = child.wait();
    let (pid, _) = record(&dirs);
    pretend(&dirs, pid, "a1b2c3d", &wire());

    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    assert_eq!(record(&dirs), (pid, "a1b2c3d".to_string()), "the same daemon, not replaced");
    talk(stream);
    let _ = child.wait();
}

/// D313: `--bring` names the window's build, and a proxy brings it only
/// when it is that build — what it starts is itself. Of the same protocol
/// too: a window's first connection puts its own build in place (DM20).
#[test]
fn bring_replaces_the_daemon_only_with_the_windows_build() {
    let dirs = dirs();
    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    drop(stream);
    let _ = child.wait();
    let (pid, ours) = record(&dirs);
    pretend(&dirs, pid, "a1b2c3d", &wire());

    let (mut stream, mut child) = local(&dirs, &["--bring", "zzz"]);
    assert_eq!(status(&mut stream)["status"], "ready");
    assert_eq!(record(&dirs), (pid, "a1b2c3d".to_string()), "another build than this proxy's: not brought");
    drop(stream);
    let _ = child.wait();

    let (mut stream, mut child) = local(&dirs, &["--bring", &ours]);
    assert_eq!(status(&mut stream)["status"], "ready");
    let (new, build) = record(&dirs);
    assert_ne!(new, pid, "a new daemon");
    assert_eq!(build, ours);
    talk(stream);
    let _ = child.wait();
}

/// A client that does not hold back after a restart — a window afar's
/// `proxy`, which starts a daemon as soon as the lock is free — may take
/// the lock before the restarter ever sees it free (measured 2026-10-23:
/// 24 ms, against a look every 20 ms). The restarter then took a daemon
/// that had gone for one that did not stop, and said so after ten seconds.
/// Now the lock held by another process is the old daemon gone: the
/// restarter says another build came first, restarts that one too, and its
/// own build serves. The quick starter is played by the test, which takes
/// the lock the moment it is free in the name of a stand-in process.
///
/// Whether the restarter names the stand-in's build is a race the test
/// cannot win every time: a starter preempted between the old daemon's
/// release and its own take leaves the lock free for one of the
/// restarter's looks, and the restarter then brings its build over the
/// stand-in without having seen it (or before the stand-in comes at all).
/// Both ends are right; the claim is the exit code and the build that
/// serves. The words are `the_build_that_came_is_named`'s.
#[test]
fn a_restart_outrun_by_a_quick_starter_brings_its_build_after_all() {
    use std::io::Write;
    let dirs = dirs();
    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    drop(stream);
    let _ = child.wait();
    let (old, ours) = record(&dirs);
    let lock = dirs.runtime.join("daemon.lock");
    let mut stand_in = Command::new("sleep").arg("60").spawn().unwrap();
    let stand_in_pid = stand_in.id();
    let wire = wire();
    let over = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let restarter_done = over.clone();
    let starter = std::thread::spawn(move || {
        use std::sync::atomic::Ordering;
        let file = std::fs::OpenOptions::new().read(true).write(true).open(&lock).unwrap();
        let deadline = std::time::Instant::now() + WAIT;
        while !molf_platform::running::try_lock(&file, true).unwrap() {
            // The restarter's own build took the lock first: nothing to
            // outrun any more.
            if restarter_done.load(Ordering::Acquire) {
                let _ = stand_in.kill();
                let _ = stand_in.wait();
                return false;
            }
            assert!(std::time::Instant::now() < deadline, "the old daemon kept its lock");
            std::thread::yield_now();
        }
        file.set_len(0).unwrap();
        (&file).write_all(format!("{stand_in_pid} a1b2c3d {wire} {SERVER}\n").as_bytes()).unwrap();
        // Restarted in its turn, by the signal a daemon hears: it goes,
        // and its lock with it.
        let _ = stand_in.wait();
        drop(file);
        true
    });
    let restarted = Command::new(SERVER).arg("restart").args(&dirs.flags).output().unwrap();
    over.store(true, std::sync::atomic::Ordering::Release);
    let outrun = starter.join().unwrap();
    assert_eq!(restarted.status.code(), Some(0), "{restarted:?}");
    let said = String::from_utf8_lossy(&restarted.stdout);
    if !said.contains("a1b2c3d") {
        eprintln!("the restarter saw the lock free (outrun: {outrun}): {said}");
    }
    let (new, build) = record(&dirs);
    assert!(new != old && new != stand_in_pid, "a new daemon");
    assert_eq!(build, ours);
}

/// D229: the commands find the daemon as the proxy does, so one of another
/// build is never spoken to — `status` names it, `devices` refuses, and
/// `stop` stops it by its lock.
#[test]
fn the_commands_do_not_talk_to_a_daemon_of_another_build() {
    let dirs = dirs();
    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    drop(stream);
    let _ = child.wait();
    let (pid, _) = record(&dirs);
    pretend(&dirs, pid, "a1b2c3d", "other");

    let run = |command: &str| Command::new(SERVER).arg(command).args(&dirs.flags).output().unwrap();
    let status = run("status");
    assert_eq!(status.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&status.stdout).contains("a1b2c3d"), "{status:?}");
    assert!(String::from_utf8_lossy(&status.stdout).contains("\"molf-server stop\""), "{status:?}");
    // Handed over by `molf --status`: the stop it names is the one the
    // person would type.
    let via = Command::new(SERVER).args(["status", "--via-molf"]).args(&dirs.flags).output().unwrap();
    assert_eq!(via.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&via.stdout).contains("\"molf --stop\""), "{via:?}");
    assert_eq!(run("devices").status.code(), Some(2));
    // `pair` would start a daemon, and does not replace this one for it.
    let pair = run("pair");
    assert_eq!(pair.status.code(), Some(2), "{pair:?}");
    assert!(String::from_utf8_lossy(&pair.stderr).contains("a1b2c3d"), "{pair:?}");
    let stopped = run("stop");
    assert_eq!(stopped.status.code(), Some(0), "{stopped:?}");
    assert_eq!(run("status").status.code(), Some(1), "gone");
}

/// The same through `ssh`, against a real machine of this platform.
#[test]
#[ignore = "needs MOLF_TEST_SSH=host"]
fn over_ssh() {
    let host = std::env::var("MOLF_TEST_SSH").expect("MOLF_TEST_SSH=host");
    let build = String::from_utf8(Command::new(SERVER).arg("version").output().unwrap().stdout).unwrap();
    let build = build.trim();
    let remote = format!(".molf/server/{build}/molf-server");
    let copied = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "ssh {host} 'mkdir -p .molf/server/{build}' && scp -q {} {host}:{remote}",
            Path::new(SERVER).display()
        ))
        .status()
        .unwrap();
    assert!(copied.success());
    let (mut stream, mut child) = proxy(Command::new("ssh").args(["-T", &host, &format!("{remote} proxy")]));
    assert_eq!(status(&mut stream)["status"], "ready");
    talk(stream);
    let _ = child.kill();
    let _ = child.wait();
}
