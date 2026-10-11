//! `molf-server proxy`, driven the way a window drives it: its standard
//! streams are one end of a socket pair, the status line comes first, and
//! after it the window's protocol, unread by the proxy (D204, D206).
//!
//! `MOLF_TEST_SSH=host cargo test -p molf-server --test proxy -- --ignored`
//! runs the same against a real machine through `ssh`, with this build
//! copied to where a window expects it (spec/remote.md RM4, D212).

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
    let build = std::fs::read_to_string(dirs.runtime.join("daemon.build")).unwrap();
    talk(stream);
    let _ = child.wait();

    // The daemon outlives its proxy (DM1), and a second one joins it.
    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    assert_eq!(std::fs::read_to_string(dirs.runtime.join("daemon.build")).unwrap(), build);
    talk(stream);
    let _ = child.wait();
}

/// D204: a daemon of another build is named, not spoken to; `--replace`
/// stops it and starts this build's.
#[test]
fn a_daemon_of_another_build_is_named_and_replaced_on_request() {
    let dirs = dirs();
    let (mut stream, mut child) = local(&dirs, &[]);
    assert_eq!(status(&mut stream)["status"], "ready");
    drop(stream);
    let _ = child.wait();
    let ours = std::fs::read_to_string(dirs.runtime.join("daemon.build")).unwrap().trim().to_string();
    std::fs::write(dirs.runtime.join("daemon.build"), "a1b2c3d\n").unwrap();

    let (mut stream, mut child) = local(&dirs, &[]);
    let answer = status(&mut stream);
    assert_eq!(answer["status"], "build_mismatch");
    assert_eq!(answer["daemon"], "a1b2c3d");
    assert_eq!(answer["proxy"], ours.as_str());
    // Counted by its processes there, for the window's D223.
    assert_eq!(answer["sessions"], 0);
    let _ = child.wait();

    let pid = std::fs::read_to_string(dirs.runtime.join("daemon.lock")).unwrap();
    let (mut stream, mut child) = local(&dirs, &["--replace"]);
    assert_eq!(status(&mut stream)["status"], "ready");
    assert_ne!(std::fs::read_to_string(dirs.runtime.join("daemon.lock")).unwrap(), pid, "a new daemon");
    assert_eq!(std::fs::read_to_string(dirs.runtime.join("daemon.build")).unwrap().trim(), ours);
    talk(stream);
    let _ = child.wait();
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
    std::fs::write(dirs.runtime.join("daemon.build"), "a1b2c3d\n").unwrap();

    let run = |command: &str| Command::new(SERVER).arg(command).args(&dirs.flags).output().unwrap();
    let status = run("status");
    assert_eq!(status.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&status.stdout).contains("a1b2c3d"), "{status:?}");
    assert_eq!(run("devices").status.code(), Some(2));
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
