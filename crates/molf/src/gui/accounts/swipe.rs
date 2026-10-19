//! A sideways swipe over the accounts at the foot of the list turns their
//! page (D373, D376): Claude Code's, Codex's.
//!
//! A trackpad says a gesture's start and end. In between, once the fingers
//! have moved far enough to tell, the gesture is sideways or upright for
//! good; a sideways one moves the pages with the fingers, and when the
//! fingers lift the pager turns to the next page (moved left) or the one
//! before (moved right) if they went far enough — more sideways than down
//! — and settles back otherwise. What follows the end is the momentum
//! macOS keeps sending with no phase, which GPUI hands on as `Moved`:
//! outside a gesture it is ignored, or one flick would turn the page and
//! then drag it back. GPUI hands a cancelled gesture on as `Moved` too
//! (`NSEventPhaseCancelled` has no arm of its own in
//! `vendor/crates/gpui-pre-macos/src/events.rs`), so a gesture that stops
//! saying anything is ended by the pager after a moment instead
//! (`AccountSwitcher::quiet`). A wheel that tilts sideways says no phases
//! at all: each notch turns, but not twice within a moment.

use std::time::{Duration, Instant};

use gpui_kit::{ScrollDelta, TouchPhase};

/// How far the fingers move before the gesture is sideways or upright.
const DECIDE: f32 = 6.0;

/// How far the fingers move sideways before lifting them turns the page,
/// in pixels.
const FAR: f32 = 48.0;

/// How much more sideways than up or down a swipe has to be to turn: a
/// scroll down that drifts is not a turn.
const SIDEWAYS: f32 = 1.5;

/// How long after a wheel's turn the next notch is still the same turn.
const NOTCH_GAP: Duration = Duration::from_millis(300);

/// What one scroll event asks of the pager.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Swiped {
    Nothing,
    /// The fingers are down and have moved the pages this many pixels
    /// sideways since they touched: negative is to the left.
    Follow(f32),
    /// The fingers lifted. `Some(true)`: to the next page, `Some(false)`:
    /// to the one before; `None`: back to where they started.
    Lifted(Option<bool>),
    /// A notch of a tilting wheel: to the next page, or the one before.
    Notch {
        forward: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Axis {
    Sideways,
    Upright,
}

#[derive(Debug, Default)]
pub(super) struct Swipe {
    /// Within a gesture: from its start to its end.
    tracking: bool,
    /// Which way this gesture goes, once the fingers have said.
    axis: Option<Axis>,
    dx: f32,
    dy: f32,
    /// When a wheel last turned the page.
    notched: Option<Instant>,
}

impl Swipe {
    /// Takes one scroll event.
    pub(super) fn feed(&mut self, phase: TouchPhase, delta: ScrollDelta, now: Instant) -> Swiped {
        match delta {
            ScrollDelta::Lines(lines) => {
                let sideways = lines.x.abs() > 0.0 && lines.x.abs() > lines.y.abs();
                let soon = self.notched.is_some_and(|at| now.saturating_duration_since(at) < NOTCH_GAP);
                if sideways && !soon {
                    self.notched = Some(now);
                    return Swiped::Notch { forward: lines.x < 0.0 };
                }
                Swiped::Nothing
            }
            ScrollDelta::Pixels(pixels) => match phase {
                TouchPhase::Started => {
                    *self = Swipe { tracking: true, notched: self.notched, ..Default::default() };
                    Swiped::Nothing
                }
                TouchPhase::Ended | TouchPhase::Cancelled => self.lift(),
                TouchPhase::Moved => {
                    if !self.tracking {
                        return Swiped::Nothing;
                    }
                    self.dx += f32::from(pixels.x);
                    self.dy += f32::from(pixels.y);
                    if self.axis.is_none() && self.dx.abs() + self.dy.abs() >= DECIDE {
                        self.axis = Some(if self.dx.abs() > self.dy.abs() { Axis::Sideways } else { Axis::Upright });
                    }
                    match self.axis {
                        Some(Axis::Sideways) => Swiped::Follow(self.dx),
                        _ => Swiped::Nothing,
                    }
                }
            },
        }
    }

    /// The gesture is over — the fingers lifted, or it went quiet: where
    /// the pager goes.
    pub(super) fn lift(&mut self) -> Swiped {
        let was = std::mem::take(&mut self.tracking);
        if !was || self.axis != Some(Axis::Sideways) {
            return Swiped::Nothing;
        }
        let far = self.dx.abs() >= FAR && self.dx.abs() > SIDEWAYS * self.dy.abs();
        Swiped::Lifted(far.then_some(self.dx < 0.0))
    }

    /// Whether the fingers are moving the pages now.
    pub(super) fn following(&self) -> bool {
        self.tracking && self.axis == Some(Axis::Sideways)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px};

    use super::*;

    fn pixels(x: f32, y: f32) -> ScrollDelta {
        ScrollDelta::Pixels(point(px(x), px(y)))
    }

    fn run(swipe: &mut Swipe, events: &[(TouchPhase, f32, f32)]) -> Vec<Swiped> {
        let now = Instant::now();
        events.iter().map(|(phase, x, y)| swipe.feed(*phase, pixels(*x, *y), now)).collect()
    }

    #[test]
    fn the_pages_follow_the_fingers_and_turn_when_they_lift() {
        let mut swipe = Swipe::default();
        let said = run(
            &mut swipe,
            &[
                (TouchPhase::Started, 0.0, 0.0),
                (TouchPhase::Moved, -20.0, 2.0),
                (TouchPhase::Moved, -30.0, -1.0),
                (TouchPhase::Ended, 0.0, 0.0),
                // Momentum: no phase, so `Moved`, after the end.
                (TouchPhase::Moved, -80.0, 0.0),
                (TouchPhase::Moved, 40.0, 0.0),
            ],
        );
        assert_eq!(
            said,
            [
                Swiped::Nothing,
                Swiped::Follow(-20.0),
                Swiped::Follow(-50.0),
                Swiped::Lifted(Some(true)),
                Swiped::Nothing,
                Swiped::Nothing
            ]
        );
        // To the right: the page before.
        let said = run(
            &mut swipe,
            &[(TouchPhase::Started, 0.0, 0.0), (TouchPhase::Moved, 60.0, 0.0), (TouchPhase::Ended, 0.0, 0.0)],
        );
        assert_eq!(said[2], Swiped::Lifted(Some(false)));
    }

    #[test]
    fn a_short_slide_settles_back_and_a_scroll_down_never_moves_the_pages() {
        let mut swipe = Swipe::default();
        let said = run(
            &mut swipe,
            &[(TouchPhase::Started, 0.0, 0.0), (TouchPhase::Moved, -47.0, 0.0), (TouchPhase::Ended, 0.0, 0.0)],
        );
        assert_eq!(said[2], Swiped::Lifted(None), "not far enough: back");
        let said = run(
            &mut swipe,
            &[
                (TouchPhase::Started, 0.0, 0.0),
                (TouchPhase::Moved, -4.0, -20.0),
                (TouchPhase::Moved, -60.0, 0.0),
                (TouchPhase::Ended, 0.0, 0.0),
            ],
        );
        assert_eq!(said, [Swiped::Nothing; 4], "upright from the start: the pages never moved");
        // Sideways at first, then mostly down: followed, and no turn.
        let said = run(
            &mut swipe,
            &[
                (TouchPhase::Started, 0.0, 0.0),
                (TouchPhase::Moved, -10.0, 0.0),
                (TouchPhase::Moved, -40.0, -200.0),
                (TouchPhase::Ended, 0.0, 0.0),
            ],
        );
        assert_eq!(said[3], Swiped::Lifted(None));
        // Moves with no start at all — a momentum from before — never move.
        let mut fresh = Swipe::default();
        assert_eq!(run(&mut fresh, &[(TouchPhase::Moved, -500.0, 0.0)]), [Swiped::Nothing]);
    }

    /// A gesture GPUI never ends — cancelled, said as `Moved` — is ended
    /// by the pager: lifted, it is over, and its momentum moves nothing.
    #[test]
    fn a_gesture_ended_by_the_pager_is_over() {
        let mut swipe = Swipe::default();
        run(&mut swipe, &[(TouchPhase::Started, 0.0, 0.0), (TouchPhase::Moved, -70.0, 0.0)]);
        assert!(swipe.following());
        assert_eq!(swipe.lift(), Swiped::Lifted(Some(true)));
        assert!(!swipe.following());
        assert_eq!(run(&mut swipe, &[(TouchPhase::Moved, -30.0, 0.0)]), [Swiped::Nothing]);
        assert_eq!(swipe.lift(), Swiped::Nothing, "lifted once");
    }

    #[test]
    fn a_tilting_wheel_turns_a_notch_at_a_time() {
        let mut swipe = Swipe::default();
        let now = Instant::now();
        let lines = |x, y| ScrollDelta::Lines(point(x, y));
        assert_eq!(swipe.feed(TouchPhase::Moved, lines(-1.0, 0.0), now), Swiped::Notch { forward: true });
        assert_eq!(
            swipe.feed(TouchPhase::Moved, lines(-1.0, 0.0), now + NOTCH_GAP / 2),
            Swiped::Nothing,
            "the same notch"
        );
        assert_eq!(swipe.feed(TouchPhase::Moved, lines(1.0, 0.0), now + NOTCH_GAP), Swiped::Notch { forward: false });
        assert_eq!(
            swipe.feed(TouchPhase::Moved, lines(0.0, -3.0), now + NOTCH_GAP * 3),
            Swiped::Nothing,
            "a plain wheel"
        );
    }
}
