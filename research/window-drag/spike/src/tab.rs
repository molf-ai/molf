//! A tab with something alive in it.
//!
//! The question this answers is the one the drag mechanics cannot: a tab is not
//! a picture, it is a running process with a buffer and a scroll position, and
//! moving it between windows must not restart anything. Zed never answers it —
//! their only cross-window move goes through serialising to a database and
//! reopening, which for a live pty is not a move at all.
//!
//! Here the "process" is a counter driven by a background timer. It is enough:
//! what matters is whether the entity keeps running while the window that
//! showed it goes away.

use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, Task};

pub struct Tab {
    pub title: String,
    /// Stands in for everything a terminal accumulates: output, scrollback,
    /// cursor position. If this resets, the tab was recreated, not moved.
    pub ticks: u64,
    /// The task is owned by the entity, not by a window — which is the whole
    /// point of the experiment.
    _heartbeat: Task<()>,
}

impl Tab {
    pub fn new(title: &str, cx: &mut Context<Self>) -> Self {
        let heartbeat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if this.update(cx, |tab, cx| {
                    tab.ticks += 1;
                    cx.notify();
                })
                .is_err()
                {
                    // The entity is gone: nothing left to count for.
                    break;
                }
            }
        });

        Self { title: title.to_string(), ticks: 0, _heartbeat: heartbeat }
    }

    pub fn spawn(title: &str, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self::new(title, cx))
    }
}
