//! A sideways swipe over the accounts at the foot of the list turns their
//! page (D373): Claude Code's, Codex's.
//!
//! A trackpad says a gesture's start and end: what the fingers moved in
//! between is added up, and once it is far enough sideways — and more
//! sideways than down — the page turns, once per gesture. What follows the
//! end is the momentum macOS keeps sending with no phase, which GPUI hands
//! on as `Moved`: outside a gesture it is ignored, or one flick would turn
//! the page and then turn it back. A wheel that tilts sideways says no
//! phases at all: each notch turns, but not twice within a moment.

use std::time::{Duration, Instant};

use gpui_kit::{ScrollDelta, TouchPhase};

/// How far the fingers move sideways before the page turns, in pixels.
const FAR: f32 = 48.0;

/// How much more sideways than up or down a swipe has to be: a scroll
/// down that drifts is not a turn.
const SIDEWAYS: f32 = 1.5;

/// How long after a wheel's turn the next notch is still the same turn.
const NOTCH_GAP: Duration = Duration::from_millis(300);

#[derive(Debug, Default)]
pub(super) struct Swipe {
    /// Within a gesture: from its start to its end.
    tracking: bool,
    /// This gesture has turned the page already.
    turned: bool,
    dx: f32,
    dy: f32,
    /// When a wheel last turned the page.
    notched: Option<Instant>,
}

impl Swipe {
    /// Takes one scroll event; `true` when the page should turn now.
    pub(super) fn feed(&mut self, phase: TouchPhase, delta: ScrollDelta, now: Instant) -> bool {
        match delta {
            ScrollDelta::Lines(lines) => {
                let sideways = lines.x.abs() > 0.0 && lines.x.abs() > lines.y.abs();
                let soon = self.notched.is_some_and(|at| now.saturating_duration_since(at) < NOTCH_GAP);
                if sideways && !soon {
                    self.notched = Some(now);
                    return true;
                }
                false
            }
            ScrollDelta::Pixels(pixels) => match phase {
                TouchPhase::Started => {
                    *self = Swipe { tracking: true, notched: self.notched, ..Default::default() };
                    false
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    self.tracking = false;
                    false
                }
                TouchPhase::Moved => {
                    if !self.tracking || self.turned {
                        return false;
                    }
                    self.dx += f32::from(pixels.x);
                    self.dy += f32::from(pixels.y);
                    if self.dx.abs() >= FAR && self.dx.abs() > SIDEWAYS * self.dy.abs() {
                        self.turned = true;
                        return true;
                    }
                    false
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px};

    use super::*;

    fn pixels(x: f32, y: f32) -> ScrollDelta {
        ScrollDelta::Pixels(point(px(x), px(y)))
    }

    #[test]
    fn a_swipe_turns_once_and_its_momentum_never() {
        let mut swipe = Swipe::default();
        let now = Instant::now();
        let mut turns = 0;
        let gesture = [
            (TouchPhase::Started, pixels(0.0, 0.0)),
            (TouchPhase::Moved, pixels(-20.0, 2.0)),
            (TouchPhase::Moved, pixels(-30.0, -1.0)),
            (TouchPhase::Moved, pixels(-60.0, 0.0)),
            (TouchPhase::Ended, pixels(0.0, 0.0)),
            // Momentum: no phase, so `Moved`, after the end.
            (TouchPhase::Moved, pixels(-80.0, 0.0)),
            (TouchPhase::Moved, pixels(40.0, 0.0)),
        ];
        for (phase, delta) in gesture {
            turns += u32::from(swipe.feed(phase, delta, now));
        }
        assert_eq!(turns, 1);
        // The next gesture turns again, the other way too.
        assert!(!swipe.feed(TouchPhase::Started, pixels(0.0, 0.0), now));
        assert!(swipe.feed(TouchPhase::Moved, pixels(50.0, 0.0), now));
    }

    #[test]
    fn a_scroll_down_or_a_short_slide_is_no_turn() {
        let mut swipe = Swipe::default();
        let now = Instant::now();
        swipe.feed(TouchPhase::Started, pixels(0.0, 0.0), now);
        assert!(!swipe.feed(TouchPhase::Moved, pixels(-40.0, -200.0), now), "mostly down");
        assert!(!swipe.feed(TouchPhase::Moved, pixels(-30.0, 0.0), now), "still more down than sideways");
        swipe.feed(TouchPhase::Ended, pixels(0.0, 0.0), now);
        swipe.feed(TouchPhase::Started, pixels(0.0, 0.0), now);
        assert!(!swipe.feed(TouchPhase::Moved, pixels(-47.0, 0.0), now), "not far enough");
        // Moves with no start at all — a momentum from before — never turn.
        let mut fresh = Swipe::default();
        assert!(!fresh.feed(TouchPhase::Moved, pixels(-500.0, 0.0), now));
    }

    #[test]
    fn a_tilting_wheel_turns_a_notch_at_a_time() {
        let mut swipe = Swipe::default();
        let now = Instant::now();
        let lines = |x, y| ScrollDelta::Lines(point(x, y));
        assert!(swipe.feed(TouchPhase::Moved, lines(1.0, 0.0), now));
        assert!(!swipe.feed(TouchPhase::Moved, lines(1.0, 0.0), now + NOTCH_GAP / 2), "the same notch");
        assert!(swipe.feed(TouchPhase::Moved, lines(-1.0, 0.0), now + NOTCH_GAP));
        assert!(!swipe.feed(TouchPhase::Moved, lines(0.0, -3.0), now + NOTCH_GAP * 3), "a plain wheel");
    }
}
