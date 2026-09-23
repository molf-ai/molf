//! Turning engines into pictures (DM9).
//!
//! A screen is computed once per session per frame no matter how many clients
//! watch it: walking the cells is the expensive part, and doing it per viewer
//! is how a daemon ends up slower than the terminal it serves. The pump sleeps
//! on a condition until some pty has produced output; an idle daemon computes
//! nothing and wakes nobody (A8). A session nobody watches is not computed
//! either ([`Entry::render`](crate::entry::Entry::render)).

use std::{sync::Arc, time::Duration};

use crate::hub::Hub;

/// One frame at sixty hertz. Producing pictures faster than a client can draw
/// them is paying for pictures nobody sees. This is the only pace a screen
/// has on its way to a window: the window asks for no interval of its own,
/// since a second throttle behind this one adds up to a frame of latency and
/// saves nothing (PR10).
pub const FRAME: Duration = Duration::from_millis(16);

pub fn run(hub: Arc<Hub>) {
    loop {
        hub.wait_for_pump();
        pump_once(&hub);
        std::thread::sleep(FRAME);
    }
}

/// One pass over the sessions that changed.
pub fn pump_once(hub: &Hub) {
    for entry in hub.entries() {
        entry.render();
    }
}
