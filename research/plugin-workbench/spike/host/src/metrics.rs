//! Timestamps: what the "pressed it — saw it" round trip is made of.
//!
//! The rule this exists as a separate module for: **the timestamps are taken
//! by the pipeline itself, and the instrument only reads them.** The previous
//! self-check lived inside the very path it measured and therefore only worked
//! while delivery was slow: as soon as that was fixed, it fell silent. An
//! instrument built into the path being measured measures itself.

use std::time::Duration;

use crate::plugin::EventId;

/// A whole round trip, broken down into its segments.
#[derive(Debug, Clone, Copy)]
pub struct RoundTrip {
    /// Which event this round trip answers. Not read yet: it becomes the key
    /// once the probe starts matching rounds to the actions it sent.
    #[allow(dead_code)]
    pub event: EventId,
    /// How long the plugin spent thinking.
    pub call: Duration,
    /// How long the snapshot sat in the queue to the window.
    pub queued: Duration,
    /// How long applying it to the state took.
    pub applied: Duration,
    /// The round trip from sending the event to the applied snapshot.
    pub total: Duration,
    /// When the picture appeared on screen. `None` means the frame has not
    /// arrived yet.
    ///
    /// Kept apart from the rest because it is a **different promise**:
    /// applying does not depend on whether the window is visible, while pixels
    /// do — the compositor gives no frames to a hidden window, and rightly
    /// so.
    pub painted: Option<Duration>,
}

impl RoundTrip {
    /// Everything that fell into none of the named segments.
    pub fn rest(&self) -> Duration {
        self.total
            .saturating_sub(self.call)
            .saturating_sub(self.queued)
            .saturating_sub(self.applied)
    }

    pub fn describe(&self) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let painted = match self.painted {
            Some(d) => format!("{:.1} мс", ms(d)),
            None => "кадр отложен".to_string(),
        };
        format!(
            "круг {:.1} мс = вызов {:.1} + очередь {:.1} + применение {:.1} + прочее {:.1} · до пикселей {painted}",
            ms(self.total),
            ms(self.call),
            ms(self.queued),
            ms(self.applied),
            ms(self.rest()),
        )
    }
}

/// A ring of the most recent round trips. No allocations and no growth.
pub struct Metrics {
    ring: Vec<RoundTrip>,
    next: usize,
    filled: usize,
}

impl Metrics {
    pub fn new() -> Self {
        Self { ring: Vec::with_capacity(64), next: 0, filled: 0 }
    }

    pub fn push(&mut self, trip: RoundTrip) {
        if self.ring.len() < 64 {
            self.ring.push(trip);
        } else {
            self.ring[self.next] = trip;
        }
        self.next = (self.next + 1) % 64;
        self.filled = (self.filled + 1).min(64);
    }

    /// Record that the round trip has reached pixels.
    #[allow(dead_code)]
    pub fn mark_painted(&mut self, event: EventId, painted: Duration) {
        if let Some(trip) = self.ring.iter_mut().find(|t| t.event == event) {
            trip.painted = Some(painted);
        }
    }

    pub fn last(&self) -> Option<&RoundTrip> {
        if self.filled == 0 {
            return None;
        }
        let idx = (self.next + 64 - 1) % 64;
        self.ring.get(idx.min(self.ring.len().saturating_sub(1)))
    }

    #[allow(dead_code)]
    pub fn iter(&self) -> impl Iterator<Item = &RoundTrip> {
        self.ring.iter()
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}
