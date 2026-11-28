//! Turning engines into pictures (DM7).
//!
//! A screen is computed once per session per frame no matter how many clients
//! watch it: walking the cells is the expensive part, and doing it per viewer
//! is how a daemon ends up slower than the terminal it serves. The pump sleeps
//! on a condition until some pty has produced output; an idle daemon computes
//! nothing and wakes nobody. A session nobody watches is not computed
//! either ([`Entry::render_paced`](crate::entry::Entry::render_paced)).

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::hub::Hub;

/// One frame at sixty hertz, per session. Producing pictures faster than a
/// client can draw them is paying for pictures nobody sees. This is the only
/// pace a screen has on its way to a window: the window asks for no interval
/// of its own, since a second throttle behind this one adds up to a frame of
/// latency and saves nothing (PR3).
///
/// Per session, not one beat for the daemon: with a single beat, an agent
/// printing in one tab held the echo of typing in another for up to a frame
/// — p50 8 ms, p95 16 ms against 0.4 and 0.6 ms without it (research/perf).
pub const FRAME: Duration = Duration::from_millis(16);

pub fn run(hub: Arc<Hub>) {
    let mut due = None;
    loop {
        hub.wait_for_pump(due);
        due = pump_once(&hub, Instant::now());
    }
}

/// One pass over the sessions that changed. Returns when the earliest one
/// held back by its pace is due.
pub fn pump_once(hub: &Hub, now: Instant) -> Option<Instant> {
    hub.entries().iter().filter_map(|entry| entry.render_paced(now, FRAME)).min()
}
