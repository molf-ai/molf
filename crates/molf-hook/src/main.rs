//! `molf-hook <agent> <event> [payload-mode]` — what an agent CLI runs on each
//! of its hook events. It forwards one line into molf's hook socket and gets
//! out of the way:
//!
//! ```text
//! {"v":1,"agent":"claude","event":"Stop","session":7,"incarnation":2,"run":"4711-1726740000","payload":null}
//! ```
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
//! nothing.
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

fn main() {
    let mut args = std::env::args().skip(1);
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

    let payload = match mode.as_deref() {
        Some(json) if json.starts_with('{') => Some(json.to_string()),
        Some("-") => {
            let _ = stdin_with_deadline();
            None
        }
        _ => stdin_with_deadline(),
    };
    let payload = payload
        .as_deref()
        .map(str::trim)
        .filter(|json| json.starts_with('{') && json.ends_with('}'));

    let mut line = format!(
        "{{\"v\":1,\"agent\":\"{}\",\"event\":\"{}\",\"session\":{session},\"incarnation\":{incarnation},\"run\":\"{}\",\"payload\":",
        token(&agent),
        token(&event),
        token(&run),
    );
    match payload {
        // The protocol is one line per event. A raw line break can only sit
        // between JSON tokens (inside a string it is escaped), so turning it
        // into a space changes nothing about the value.
        Some(json) => line.extend(json.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c })),
        None => line.push_str("null"),
    }
    line.push_str("}\n");

    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        if let Ok(mut stream) = UnixStream::connect(&socket) {
            let _ = stream.set_write_timeout(Some(SEND_DEADLINE));
            let _ = stream.write_all(line.as_bytes());
        }
        let _ = done.send(());
    });
    let _ = finished.recv_timeout(SEND_DEADLINE);
    // Returning from `main` exits the process without joining the thread,
    // which is the point: a connect that never returns is simply abandoned.
}

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse().ok()
}

/// Names reach the line unescaped, so they are reduced to characters that need
/// no escaping. Nothing molf generates contains anything else.
fn token(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
        .take(96)
        .collect()
}

fn stdin_with_deadline() -> Option<String> {
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        let read = std::io::stdin().lock().read_to_string(&mut text);
        let _ = done.send(read.ok().map(|_| text));
    });
    finished.recv_timeout(STDIN_DEADLINE).ok().flatten()
}
