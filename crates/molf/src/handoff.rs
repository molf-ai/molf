//! `molf` where there is no display — over ssh, on a TTY, in a tmux pane
//! that still has the environment it was started in (D317, D323).
//!
//! A window here would be one nobody sees, and it would take the seat (A4).
//! So this process never becomes a window: it hands its request to the
//! window that holds the seat, as every second `molf` does, and says where
//! it went; with no such window, it says so and starts nothing — not a
//! daemon, not a seat. The one call answers both questions at once: the
//! daemon checks for the holder and queues the request under one lock, and
//! answers only once the window exists (`seat.rs`), so there is no gap
//! between asking and handing over.

use std::{path::PathBuf, time::Duration};

use molf_client::{
    Client,
    daemon::{self, Wait},
};
use molf_platform::Dirs;
use molf_proto::{Call, CallResult, ClientHello, Encoding, RefusedReason, Role, WirePath};

use crate::t;

/// How long the window may take to open, after the daemon answered.
const OPENED: Duration = Duration::from_secs(10);
/// How long a daemon that holds its lock may take to show its socket.
const REACHED: Duration = Duration::from_secs(2);

/// The exit code of `molf`, having said what happened.
pub fn run(dirs: &Dirs, cwd: Option<PathBuf>, stop_all: bool) -> i32 {
    let Some(client) = reach(dirs) else {
        eprintln!("{}", t!("cli-no-display"));
        return 1;
    };
    let shown = cwd.as_ref().map(|dir| dir.display().to_string());
    let call =
        Call::OpenWindow { request_id: crate::gui::host::link::request_id(), cwd: cwd.map(WirePath::new), stop_all };
    match client.call_blocking(call, OPENED) {
        CallResult::Ok => {
            let said = match (stop_all, shown) {
                (true, _) => t!("cli-stop-all-asked-there"),
                (false, Some(path)) => t!("cli-window-opened-there", path = path),
                (false, None) => t!("cli-window-shown-there"),
            };
            println!("{said}");
            0
        }
        CallResult::Error(error) if error.reason() == Some(RefusedReason::NoGui) => {
            eprintln!("{}", t!("cli-no-window-to-hand-to"));
            1
        }
        other => {
            tracing::debug!(?other, "the window did not confirm");
            eprintln!("{}", t!("cli-window-unconfirmed"));
            1
        }
    }
}

/// The running daemon as a watcher: one that asks for no seat, keeps
/// nothing alive (DM3) and says no desktop — it has none. Never started.
fn reach(dirs: &Dirs) -> Option<std::sync::Arc<Client>> {
    let wait = Wait { give_up: Some(REACHED), ..Default::default() };
    let stream = daemon::ensure(dirs, molf_proto::WIRE, None, None, false, &wait)
        .inspect_err(|error| tracing::debug!("no daemon to hand to: {error:?}"))
        .ok()?;
    let hello = ClientHello::new(&format!("molf-handoff/{}", env!("CARGO_PKG_VERSION")), Role::Watcher);
    let (framed, hello) = molf_client::over(stream, Encoding::MessagePack, hello).ok()?;
    Client::start(framed, hello, Box::new(|_| {})).ok()
}
