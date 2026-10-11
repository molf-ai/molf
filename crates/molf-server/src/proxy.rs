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
//! {"status":"failed"}
//! ```
//!
//! Codes, not sentences: the window words them from its own catalogue.
//! `sessions` is counted by the daemon's processes (`null` when they could
//! not be read), so the window replaces an empty one without asking
//! (D223). On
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
    sync::atomic::AtomicBool,
};

use molf_client::daemon::{self, NoDaemon};
use molf_platform::Dirs;

pub fn run(dirs: &Dirs, replace: bool, build: &str) -> i32 {
    // The window gives up on its own after a minute and ends `ssh`, and
    // this process with it; nothing here gives up sooner (D66).
    let never = AtomicBool::new(false);
    let mut start = || daemon::spawn(&std::env::current_exe()?, dirs);
    let socket = match daemon::ensure(dirs, build, Some(&mut start), replace, &never) {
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
        Err(error) => {
            tracing::error!("proxy: no daemon to join: {error}");
            say(r#"{"status":"failed"}"#);
            return 1;
        }
    };
    point_agent_link(dirs);
    say(r#"{"status":"ready"}"#);
    pipe(socket);
    0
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
