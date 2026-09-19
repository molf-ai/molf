//! Looking at a session without touching it.
//!
//! A scenario asserts on what is on a terminal's screen, and a screenshot
//! cannot be asserted on. So it attaches the way the command line would: as an
//! observer, which neither resizes nor scrolls what the person sees (DM10).

use std::{path::Path, time::Duration};

use molf_client::{Client, Event};
use molf_proto::{Call, CallResult, Encoding, ScreenReplica, SessionInfo};

const ANSWER: Duration = Duration::from_secs(5);

fn connect(socket: &Path) -> Option<std::sync::Arc<Client>> {
    let (framed, hello) = molf_client::connect(socket, Encoding::MessagePack, "molf-xtask", &["screen.delta"]).ok()?;
    Client::start(framed, hello, Box::new(|_: Event| {})).ok()
}

pub fn sessions(socket: &Path) -> Vec<SessionInfo> {
    let Some(client) = connect(socket) else { return Vec::new() };
    match client.call_blocking(Call::ListSessions, ANSWER) {
        CallResult::Sessions { sessions, .. } => sessions,
        _ => Vec::new(),
    }
}

pub fn screen(socket: &Path, ordinal: u32) -> Option<String> {
    let client = connect(socket)?;
    let CallResult::Sessions { sessions, .. } = client.call_blocking(Call::ListSessions, ANSWER) else { return None };
    let session = sessions.into_iter().find(|s| s.ordinal == ordinal)?;
    let attach = Call::Attach { session: session.id, cols: session.cols, rows: session.rows, interval_ms: None, observer: true };
    let CallResult::Screen { screen } = client.call_blocking(attach, ANSWER) else { return None };
    let mut replica = ScreenReplica::default();
    replica.apply(&screen);
    Some(
        replica
            .screen
            .rows
            .iter()
            .map(|row| row.iter().map(|span| span.text()).collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
