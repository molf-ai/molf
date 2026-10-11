//! `molf-server proxy [--replace]`: what a window on another machine runs
//! through `ssh` (D201). It makes sure this machine's daemon runs — of this
//! build — and then joins its own standard streams to the daemon's socket.
//! The protocol is the window's and the daemon's; the proxy is a pipe and
//! reads none of it (D206).
//!
//! Before the pipe, one line, the only thing that must be read across
//! builds (D204), so it is simpler than the protocol and never changes:
//!
//! ```text
//! {"status":"ready"}
//! {"status":"build_mismatch","daemon":"a1b2c3d","proxy":"e4f5g6h"}
//! {"status":"failed"}
//! ```
//!
//! Codes, not sentences: the window words them from its own catalogue. On
//! `build_mismatch` the proxy leaves; `--replace` stops the daemon of the
//! other build first — every session on it stops with it — and starts this
//! one.
//!
//! The daemon it starts is detached like the window's (DM1, DM2), so a
//! dropped `ssh` or a closed window leaves it running; it goes by DM3. Its
//! environment is the login shell's, which every daemon takes for itself
//! (`login.rs`, D208), not that of `ssh host cmd`, which on most systems
//! has not read the person's profile (research/remote-ssh §2).

use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use molf_platform::Dirs;

/// How long a starting daemon may take to answer on its socket.
const START: Duration = Duration::from_secs(10);
/// How long a replaced daemon may take to let go of its lock.
const LEAVE: Duration = Duration::from_secs(10);

pub fn run(dirs: &Dirs, replace: bool, build: &str) -> i32 {
    match ready(dirs, replace, build) {
        Ok(Ready::Yes) => {}
        Ok(Ready::Mismatch(daemon)) => {
            say(&format!(r#"{{"status":"build_mismatch","daemon":{},"proxy":{}}}"#, json(&daemon), json(build)));
            return 0;
        }
        Err(error) => {
            tracing::error!("proxy: no daemon to join: {error}");
            say(r#"{"status":"failed"}"#);
            return 1;
        }
    }
    point_agent_link(dirs);
    let socket = match connect(dirs) {
        Ok(socket) => socket,
        Err(error) => {
            tracing::error!("proxy: the daemon's socket: {error}");
            say(r#"{"status":"failed"}"#);
            return 1;
        }
    };
    say(r#"{"status":"ready"}"#);
    pipe(socket);
    0
}

enum Ready {
    Yes,
    /// A daemon of another build answers; this is its build.
    Mismatch(String),
}

/// Whether a daemon runs is asked of its lock, not of its socket: a
/// connection opened only to look is a broken handshake in the daemon's log
/// every time a window connects.
fn ready(dirs: &Dirs, replace: bool, build: &str) -> io::Result<Ready> {
    dirs.ensure_runtime()?;
    if lock_held(dirs)? {
        let running = std::fs::read_to_string(dirs.build_file()).map(|s| s.trim().to_string()).unwrap_or_default();
        if running == build {
            return Ok(Ready::Yes);
        }
        if !replace {
            // A daemon from before builds were written down has none.
            return Ok(Ready::Mismatch(if running.is_empty() { "unknown".into() } else { running }));
        }
        stop_daemon(dirs)?;
    }
    start_daemon(dirs)?;
    Ok(Ready::Yes)
}

/// The daemon's socket, waiting for a daemon that is still starting: it
/// takes the lock, writes its build, then binds.
fn connect(dirs: &Dirs) -> io::Result<UnixStream> {
    let deadline = Instant::now() + START;
    loop {
        match UnixStream::connect(dirs.socket()) {
            Ok(socket) => return Ok(socket),
            Err(error) if Instant::now() > deadline => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// `SIGTERM` to the pid in the lock file, then a wait for the lock to come
/// free. Its sessions end as in a crash, and their records stay: the new
/// daemon brings them back as DM13 says, in their folders.
fn stop_daemon(dirs: &Dirs) -> io::Result<()> {
    let pid: libc::pid_t = std::fs::read_to_string(dirs.lock())?
        .trim()
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "no pid in the daemon's lock file"))?;
    // SAFETY: a plain syscall. The pid is read under the daemon's own lock,
    // which it holds for its whole life, so the number is its.
    if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let deadline = Instant::now() + LEAVE;
    while lock_held(dirs)? {
        if Instant::now() > deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the other daemon did not leave in time"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn lock_held(dirs: &Dirs) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let file = match std::fs::OpenOptions::new().read(true).open(dirs.lock()) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    // SAFETY: plain syscalls on a descriptor we own.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
        return Ok(false);
    }
    Ok(true)
}

/// This file with `daemon`. It detaches itself; the parent half exits at
/// once and is waited for. Its environment is the login shell's, which the
/// daemon finds itself (`login.rs`, D208): what `ssh host cmd` has is not
/// what it runs with.
fn start_daemon(dirs: &Dirs) -> io::Result<()> {
    Command::new(std::env::current_exe()?)
        .arg("daemon")
        .args(dirs.as_args())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(drop)
}

/// Sessions take `SSH_AUTH_SOCK` from a link that follows the newest
/// connection, so `git push` in a session works while somebody is connected
/// with a forwarded agent, rather than with the agent of whoever started the
/// daemon days ago — gone with their connection (tmux's
/// `update-environment`).
fn point_agent_link(dirs: &Dirs) {
    let Some(agent) = std::env::var_os("SSH_AUTH_SOCK").filter(|a| Path::new(a).is_absolute()) else { return };
    let link = dirs.ssh_agent_link();
    let fresh = dirs.runtime.join(format!("ssh-agent.sock.{}", std::process::id()));
    let _ = std::fs::remove_file(&fresh);
    if let Err(error) = std::os::unix::fs::symlink(&agent, &fresh).and_then(|()| std::fs::rename(&fresh, &link)) {
        tracing::warn!("proxy: the ssh agent link not moved: {error}");
        let _ = std::fs::remove_file(&fresh);
    }
}

/// The status line, flushed before a byte of the protocol.
fn say(line: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

fn json(text: &str) -> String {
    let escaped: String = text.chars().filter(|c| !c.is_control()).collect::<String>().replace('\\', r"\\");
    format!("\"{}\"", escaped.replace('"', "\\\""))
}

/// Standard input into the socket, the socket into standard output, until
/// either side is done. The window's end closing is the end: the daemon
/// sees the connection go, as it would a window's.
fn pipe(socket: UnixStream) {
    let mut to_daemon = match socket.try_clone() {
        Ok(socket) => socket,
        Err(error) => return tracing::error!("proxy: {error}"),
    };
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut to_daemon);
        let _ = to_daemon.shutdown(std::net::Shutdown::Write);
    });
    let mut from_daemon = socket;
    let mut out = io::stdout().lock();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match from_daemon.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            // Flushed per read: a frame held back waits for the next one.
            Ok(n) => {
                if out.write_all(&buffer[..n]).and_then(|()| out.flush()).is_err() {
                    break;
                }
            }
        }
    }
}
