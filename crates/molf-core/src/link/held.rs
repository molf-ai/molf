//! Typing held across a restart (holders.md, «Нажатия в разрыве»): a
//! daemon that said it restarts is away for a second, its sessions stay,
//! and what the person typed meanwhile is for the next one. The window and
//! the phone hold it alike; each carries it out with its own connection.

use std::time::{Duration, Instant};

use molf_proto::{InputEvent, SessionId};

/// How long typing is held for the next daemon. Past it a person who typed
/// into nothing is told so by the rows, not by keys arriving late.
pub const HOLD_INPUT: Duration = Duration::from_secs(5);

/// What was typed while the daemon was away: by session id, which the next
/// daemon keeps, and only for a moment.
#[derive(Debug, Default)]
pub struct Held {
    until: Option<Instant>,
    input: Vec<(SessionId, u32, InputEvent)>,
}

impl Held {
    /// The daemon said it restarts: what is typed from `now` on is kept
    /// until the next connection, for `HOLD_INPUT`.
    pub fn start(&mut self, now: Instant) {
        self.until = Some(now + HOLD_INPUT);
        self.input.clear();
    }

    /// Whether typing is held at `now`: a view takes keys although it is
    /// not connected.
    pub fn holding(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }

    /// Input with no connection to take it: kept while holding, dropped
    /// otherwise — as the view shows it would be.
    pub fn keep(&mut self, now: Instant, session: SessionId, incarnation: u32, event: InputEvent) {
        if self.holding(now) {
            self.input.push((session, incarnation, event));
        }
    }

    /// A connection is up: what was held, in the order typed, while still in
    /// time. The hold is over either way.
    pub fn release(&mut self, now: Instant) -> Vec<(SessionId, u32, InputEvent)> {
        let input = std::mem::take(&mut self.input);
        let in_time = self.holding(now);
        self.until = None;
        if in_time { input } else { Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> InputEvent {
        InputEvent::Text { text: text.into() }
    }

    /// Nothing is kept unless a restart was said; what is kept goes to the
    /// next connection in order, once.
    #[test]
    fn typing_is_kept_only_after_a_restart_and_given_once() {
        let t0 = Instant::now();
        let mut held = Held::default();
        held.keep(t0, SessionId(1), 1, text("lost"));
        assert!(held.release(t0).is_empty(), "no restart, nothing held");

        held.start(t0);
        assert!(held.holding(t0));
        held.keep(t0, SessionId(1), 1, text("a"));
        held.keep(t0, SessionId(2), 3, text("b"));
        let given = held.release(t0 + Duration::from_secs(1));
        assert_eq!(given, vec![(SessionId(1), 1, text("a")), (SessionId(2), 3, text("b"))]);
        assert!(!held.holding(t0), "the hold ends with the connection");
        assert!(held.release(t0).is_empty());
    }

    /// Past `HOLD_INPUT` nothing is kept, and what was kept is not given.
    #[test]
    fn a_hold_runs_out() {
        let t0 = Instant::now();
        let mut held = Held::default();
        held.start(t0);
        held.keep(t0, SessionId(1), 1, text("early"));
        let late = t0 + HOLD_INPUT;
        assert!(!held.holding(late));
        held.keep(late, SessionId(1), 1, text("late"));
        assert!(held.release(late).is_empty());
    }
}
