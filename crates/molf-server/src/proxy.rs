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
//! {"status":"build_mismatch","daemon":"a1b2c3d","proxy":"e4f5g6h","sessions":2}
//! {"status":"failed","log":"/home/u/.local/state/molf/daemon.log"}
//! ```
//!
//! Codes, not sentences: the window words them from its own catalogue.
//! `sessions` is counted by the daemon's processes (`null` when they could
//! not be read), so the window replaces an empty one without asking
//! (D223). `failed` names the daemon's log there, where it says why; a
//! window that does not know the field reads `failed` alone. On
//! `build_mismatch` the proxy leaves; `--replace` stops the daemon of the
//! other build first — every session on it stops with it — and starts this
//! one.
//!
//! The daemon is found and started the way every client here finds it
//! (`molf_client::daemon`), detached like the window's (DM1, DM2), so a
//! dropped `ssh` or a closed window leaves it running; it goes by DM3. Its
//! environment is the login shell's, which every daemon takes for itself
//! (`login.rs`, D208), not that of `ssh host cmd`, which on most systems
//! has not read the person's profile (research/remote-ssh §2).

use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use molf_client::daemon::{self, NoDaemon, Wait};
use molf_platform::Dirs;

/// How long, all told, the daemon's lock may stay free without a socket
/// before the proxy says `failed`: a daemon that dies at start is not
/// started again for ever. A daemon on its way holds the lock and is
/// waited for, however long its login shell takes (D208).
const START: Duration = Duration::from_secs(10);

pub fn run(dirs: &Dirs, replace: bool, build: &str) -> i32 {
    // Nothing tells this process that `ssh` is gone while it waits: it has
    // no terminal, so no SIGHUP comes. Its standard input closing is that
    // word, and the wait ends with it.
    let gone = Arc::new(AtomicBool::new(false));
    watch_input(gone.clone());
    let wait = Wait { cancel: Some(gone), give_up: Some(START) };
    let mut start = || daemon::spawn(&std::env::current_exe()?, dirs);
    let socket = match daemon::ensure(dirs, build, Some(&mut start), replace, &wait) {
        Ok(socket) => socket,
        Err(NoDaemon::OtherBuild { build: daemon, sessions }) => {
            // Counted here, where its processes are, so that the window
            // treats a computer afar as it treats its own (D223).
            let sessions = sessions.map_or("null".to_string(), |n| n.to_string());
            say(&format!(
                r#"{{"status":"build_mismatch","daemon":{},"proxy":{},"sessions":{sessions}}}"#,
                json(&daemon),
                json(build)
            ));
            return 0;
        }
        Err(NoDaemon::Cancelled) => {
            tracing::info!("proxy: the window left before a daemon answered");
            return 1;
        }
        Err(error) => {
            tracing::error!("proxy: no daemon to join: {error}");
            say(&format!(r#"{{"status":"failed","log":{}}}"#, json(&dirs.daemon_log().display().to_string())));
            return 1;
        }
    };
    point_agent_link(dirs);
    say(r#"{"status":"ready"}"#);
    pipe(socket);
    0
}

/// Sets `gone` once standard input hangs up. Polled for the hang-up alone,
/// never read: the window sends nothing before the status line, and
/// whatever it sends after belongs to the daemon.
fn watch_input(gone: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new().name("proxy-input".into()).spawn(move || {
        loop {
            // No events asked for: `poll` reports a hang-up and an error
            // whatever is asked, and data waiting is not one of them.
            let mut fd = libc::pollfd { fd: libc::STDIN_FILENO, events: 0, revents: 0 };
            // SAFETY: one pollfd that lives across the call.
            let ready = unsafe { libc::poll(&mut fd, 1, -1) };
            if ready > 0 && fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                gone.store(true, Ordering::Release);
                return;
            }
            if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return;
            }
        }
    });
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
