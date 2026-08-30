//! The envelope: what the plugin thread hands to the window.
//!
//! Besides the update itself, the envelope carries **timestamps** taken at the
//! points every answer passes through. This is not debugging scaffolding to be
//! removed later: without them "it lags" stays a symptom rather than a
//! diagnosis, and fixing has to be done by guesswork — that has already cost
//! us a day.
//!
//! The timestamps are taken by the pipeline itself, always and cheaply. The
//! tool that reads them lives outside and takes no part in the delivery path:
//! the previous self-check was built into the path being measured and only
//! worked while delivery was slow.

use std::sync::Arc;
use std::time::Instant;

use molf_contract::{Node, StatusItem, Tone};

/// An event number. It ties an answer back to whatever caused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EventId(pub u64);

/// What the plugin tells the window.
#[derive(Debug, Clone)]
pub enum Update {
    /// A new panel snapshot.
    ///
    /// It travels as a shared pointer rather than as a tree: from the plugin
    /// thread all the way to drawing, the tree is never copied once.
    Panel(Arc<Node>),
    /// A line in the status bar.
    Status(StatusItem),
    /// Put text into an input field — clear it after a submit or pre-fill a
    /// draft.
    SetInput { id: String, value: String },
    /// Say something to the human. The presentation is the host's.
    Notify { text: String, tone: Tone },
    /// How the plugin is feeling.
    Health(Health),
}

/// The plugin's state as the human sees it — and therefore part of the
/// contract with them, not an internal detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    Ok,
    /// Thinking for longer than it was given. The panel does not go blank
    /// meanwhile: the last snapshot stays on it, just marked.
    Unresponsive,
    Restarted { after: String, count: u32 },
    /// Crashed too often; from here on a human is needed.
    GaveUp { after: String },
    /// Broke the contract: sent a snapshot that is too big, or garbage.
    Misbehaved { what: String },
}

/// An update together with its timestamps.
#[derive(Debug, Clone)]
pub struct Envelope {
    pub update: Update,
    /// Which event this answers. `None` means the plugin spoke on its own (a
    /// restart, an "unresponsive" mark).
    pub cause: Option<EventId>,
    /// When it was put on the queue to the window.
    pub queued_at: Instant,
    /// How long the plugin spent thinking about this answer.
    pub call_micros: u64,
}

impl Envelope {
    pub fn new(update: Update, cause: Option<EventId>, call_micros: u64) -> Self {
        Self { update, cause, queued_at: Instant::now(), call_micros }
    }
}
