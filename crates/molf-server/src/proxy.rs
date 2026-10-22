//! `molf-server proxy [--replace]`: what a window on another machine runs
//! through `ssh` (D201). It makes sure this machine's daemon runs — of this
//! protocol, of whatever build (D286) — and then joins its own standard streams to the daemon's socket.
//! The protocol is the window's and the daemon's; the proxy is a pipe and
//! reads none of it (D206).
//!
//! Before the pipe, one line, the only thing that must be read across
//! builds (D204), so it is simpler than the protocol and never changes:
//! `molf_proto::ProxyStatus`, the type the window reads it with.
//!
//! Codes, not sentences: the window words them from its own catalogue.
//! `sessions` is counted by the daemon's processes (`null` when they could
//! not be read), so the window replaces an empty one without asking
//! (D223). `failed` names the daemon's log there, where it says why; a
//! window that does not know the field reads `failed` alone. On
//! `build_mismatch` — a daemon of another protocol — the proxy leaves;
//! `--replace` stops that daemon first — every session on it stops with it — and starts this
//! one.
//!
//! The daemon is found and started the way every client here finds it
//! (`molf_client::daemon`), detached like the window's (DM1, DM2), so a
//! dropped `ssh` or a closed window leaves it running; it goes by DM3. Its
//! environment is the login shell's, which every daemon takes for itself
//! (`login.rs`, D208), not that of `ssh host cmd`, which on most systems
//! has not read the person's profile (research/remote-ssh §2).

#[cfg(unix)]
use std::path::Path;
use std::{
    io::{self, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use molf_client::daemon::{self, NoDaemon, Wait};
use molf_platform::{Dirs, socket::UnixStream};
use molf_proto::ProxyStatus;

/// `start` is how long, all told, the daemon's lock may stay free without a
/// socket before the proxy says `failed` (`Timing::start`). A daemon on its
/// way holds the lock and is waited for, however long its login shell takes
/// (D208).
pub fn run(dirs: &Dirs, bring: bool, replace: bool, build: &str, start: Duration) -> i32 {
    // Nothing tells this process that `ssh` is gone while it waits: it has
    // no terminal, so no SIGHUP comes. Its standard input closing is that
    // word, and the wait ends with it.
    let gone = Arc::new(AtomicBool::new(false));
    let flag = gone.clone();
    molf_platform::process::on_input_closed(move || flag.store(true, Ordering::Release));
    // A server put here without its holder — a copy of a build before
    // holders, a hand that copied one file — would start sessions that
    // fail: the window is told the server is missing, and puts both.
    #[cfg(unix)]
    if !std::env::current_exe().is_ok_and(|exe| molf_hold::beside(&exe).is_file()) {
        let platform = std::process::Command::new("uname")
            .arg("-sm")
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default();
        // Where a window puts its copy (D212): first of the places it looks.
        let home = std::env::var("HOME").unwrap_or_default();
        let path = format!("{home}/.molf/server/{build}/molf-server");
        tracing::warn!("proxy: no molf-hold beside this molf-server; the window is told to put one at {path}");
        say(&ProxyStatus::Missing { platform, path });
        return 1;
    }
    let wait = Wait { cancel: Some(gone), give_up: Some(start) };
    let mut start = || daemon::spawn(&std::env::current_exe()?, dirs);
    let bring = bring.then_some(build);
    let socket = match daemon::ensure(dirs, molf_proto::WIRE, Some(&mut start), bring, replace, &wait) {
        Ok(socket) => socket,
        Err(NoDaemon::OtherBuild { build: daemon, sessions, keeps }) => {
            // Counted here, where its processes are, so that the window
            // treats a host afar as it treats its own (D223).
            say(&ProxyStatus::BuildMismatch { daemon, proxy: build.to_string(), sessions, keeps });
            return 0;
        }
        Err(NoDaemon::Cancelled) => {
            tracing::info!("proxy: the window left before a daemon answered");
            return 1;
        }
        Err(error) => {
            tracing::error!("proxy: no daemon to join: {error}");
            say(&ProxyStatus::Failed { log: Some(dirs.daemon_log().display().to_string()) });
            return 1;
        }
    };
    #[cfg(unix)]
    point_agent_link(dirs);
    say(&ProxyStatus::Ready);
    pipe(socket);
    0
}

/// Sessions take `SSH_AUTH_SOCK` from a link that follows the newest
/// connection, so `git push` in a session works while somebody is connected
/// with a forwarded agent, rather than with the agent of whoever started the
/// daemon days ago — gone with their connection (tmux's
/// `update-environment`). On Windows the agent is a named pipe, the same
/// for every connection.
#[cfg(unix)]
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
fn say(status: &ProxyStatus) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{}", status.line()).and_then(|()| out.flush());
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
