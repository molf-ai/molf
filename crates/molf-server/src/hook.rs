//! `molf-hook <agent> <event> [payload-mode]` — what an agent CLI runs on each
//! of its hook events. `molf-hook` is a link to `molf-server` in the runtime
//! directory, and `main` recognises the name; `molf-server hook …` is the same
//! thing spelled out. It opens one connection to molf's hook socket, writes a
//! header line with the address and then the CLI's payload as it came, shuts
//! it down and gets out of the way:
//!
//! ```text
//! {"v":2,"agent":"claude","event":"Stop","session":7,"incarnation":2,"run":"4711-1726740000"}
//! {"session_id":"…","stop_hook_active":false}
//! ```
//!
//! The version and the rest of the protocol are the listener's, in
//! `molf-agents/src/listen.rs`; this side only has to write it.
//!
//! The third argument says where the agent's JSON comes from:
//!
//! - absent — stdin (how both Claude Code and Codex deliver a hook's input);
//! - `-` — the event needs no payload: stdin is drained and thrown away, so a
//!   tool call's arguments or a file's contents never leave the agent;
//! - `{…}` — the JSON itself, for a CLI that appends it to argv (Codex's
//!   legacy `notify` does; molf does not configure it, see `molf-agents`).
//!
//! The translation of an event into a state lives on the daemon's side of the
//! socket. This program knows nothing about any agent, on purpose: it runs on
//! every tool call, so it has no dependencies, parses nothing and decides
//! nothing — the payload is not even looked at, the daemon reads it apart from
//! the address.
//!
//! It used to be a binary of its own, for a fast start. A static
//! `molf-server` starts as fast (plan/remote.md, step 2, measured), and one
//! file is what goes to a server. `main` reaches this before anything else —
//! no logging, no directories.
//!
//! It must never get in the agent's way. It prints nothing, always exits 0,
//! and every step has a deadline — an agent waits for its hooks, so a stuck
//! daemon must cost the agent a second at most, not its turn. Outside molf, or
//! with an incomplete address, it does nothing at all.

use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::mpsc,
    thread,
    time::Duration,
};

/// How long the agent gets to hand over its JSON. Both CLIs write it and close
/// the pipe at once; the deadline is for the one that does not.
const STDIN_DEADLINE: Duration = Duration::from_millis(500);

/// Connecting to a unix socket blocks while the listener's backlog is full,
/// and `connect` takes no timeout in std — hence a thread and a wait on it.
const SEND_DEADLINE: Duration = Duration::from_millis(500);

/// `args` are what follows the program's name (or `hook`).
pub fn run(mut args: impl Iterator<Item = String>) {
    let (Some(agent), Some(event)) = (args.next(), args.next()) else {
        return;
    };
    let mode = args.next();

    // All four or nothing: an event that cannot be addressed to a session, its
    // pty and the agent run is one the daemon could only guess about.
    let Some(socket) = std::env::var_os("MOLF_SOCKET") else {
        return;
    };
    let Some(session) = number("MOLF_SESSION") else { return };
    let Some(incarnation) = number("MOLF_INCARNATION") else {
        return;
    };
    let Ok(run) = std::env::var("MOLF_AGENT_RUN") else {
        return;
    };

    let payload = match mode {
        Some(json) if json.starts_with('{') => json.into_bytes(),
        Some(mode) if mode == "-" => {
            let _ = stdin_with_deadline();
            Vec::new()
        }
        _ => stdin_with_deadline().unwrap_or_default(),
    };

    let header = format!(
        "{{\"v\":2,\"agent\":\"{}\",\"event\":\"{}\",\"session\":{session},\"incarnation\":{incarnation},\"run\":\"{}\"}}\n",
        token(&agent),
        token(&event),
        token(&run),
    );

    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        if let Ok(mut stream) = UnixStream::connect(&socket) {
            let _ = stream.set_write_timeout(Some(SEND_DEADLINE));
            let _ = stream.write_all(header.as_bytes()).and_then(|()| stream.write_all(&payload));
            // End of file is what completes the event, and it must be in the
            // socket before this process exits and the agent runs its next
            // hook (see the listener on order).
            let _ = stream.shutdown(std::net::Shutdown::Write);
        }
        let _ = done.send(());
    });
    let _ = finished.recv_timeout(SEND_DEADLINE);
    // `main` exits the process when this returns, without joining the
    // thread, which is the point: a connect that never returns is simply
    // abandoned.
}

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse().ok()
}

/// Names reach the header unescaped, so they are reduced to characters that
/// need no escaping. Nothing molf generates contains anything else.
fn token(raw: &str) -> String {
    raw.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':')).take(96).collect()
}

fn stdin_with_deadline() -> Option<Vec<u8>> {
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = std::io::stdin().lock().read_to_end(&mut bytes);
        let _ = done.send(read.ok().map(|_| bytes));
    });
    finished.recv_timeout(STDIN_DEADLINE).ok().flatten()
}
