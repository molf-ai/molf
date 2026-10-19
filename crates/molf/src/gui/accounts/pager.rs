//! Where the accounts' pages stand while they move (D376): with the
//! fingers, sliding to a page, settling back, bouncing at an edge. A
//! position is in pages from the first — `0.0` is Claude Code's page,
//! `1.0` Codex's, `0.4` the two side by side — so the strip of pages and
//! the marker of the segmented control move by the one number, and a
//! position never needs the zone's width once the fingers' pixels are
//! turned into pages.
//!
//! Plain arithmetic of a moment the caller passes in: the switcher asks
//! for frames while `moving` says so, and a test needs no clock.

use std::time::{Duration, Instant};

/// How long a page slides into place: long enough to be seen going the
/// way the fingers went, short enough not to wait on.
pub(super) const SLIDE: Duration = Duration::from_millis(180);

/// How long a bounce at an edge takes, out and back.
pub(super) const BOUNCE: Duration = Duration::from_millis(240);

/// How far a bounce goes, in pages.
const BOUNCE_REACH: f32 = 0.06;

/// How much an edge gives under the fingers past the last page: `UIScrollView`'s
/// figure, which people's hands know.
const GIVE: f32 = 0.55;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Motion {
    /// From `from` to the page shown.
    Slide { from: f32, started: Instant },
    /// Out toward a page that is not there, and back.
    Bounce { forward: bool, started: Instant },
}

#[derive(Debug, Default)]
pub(super) struct Pager {
    /// How far the fingers have pulled the pages, in pages: positive
    /// toward the next one.
    pull: f32,
    motion: Option<Motion>,
}

impl Pager {
    /// Where the pages stand at `now`, page `at` of `count` being the one
    /// shown.
    pub(super) fn position(&self, at: usize, count: usize, now: Instant) -> f32 {
        let at = at as f32;
        match self.motion {
            Some(Motion::Slide { from, started }) => from + (at - from) * ease_out(progress(started, SLIDE, now)),
            Some(Motion::Bounce { forward, started }) => {
                let out = (std::f32::consts::PI * progress(started, BOUNCE, now)).sin() * BOUNCE_REACH;
                if forward { at + out } else { at - out }
            }
            None => within(at + self.pull, count),
        }
    }

    /// Whether the pages are still on their way at `now`.
    pub(super) fn moving(&self, now: Instant) -> bool {
        match self.motion {
            Some(Motion::Slide { started, .. }) => now.saturating_duration_since(started) < SLIDE,
            Some(Motion::Bounce { started, .. }) => now.saturating_duration_since(started) < BOUNCE,
            None => false,
        }
    }

    /// The fingers have pulled the pages `pull` pages from the one shown.
    pub(super) fn follow(&mut self, pull: f32) {
        self.motion = None;
        self.pull = pull;
    }

    /// From `from` to the page shown, starting `now`: a turn, or a settle
    /// back after the fingers.
    pub(super) fn slide(&mut self, from: f32, now: Instant) {
        self.motion = Some(Motion::Slide { from, started: now });
        self.pull = 0.0;
    }

    /// Toward a page that is not there and back: what a turn past the last
    /// page does.
    pub(super) fn bounce(&mut self, forward: bool, now: Instant) {
        self.motion = Some(Motion::Bounce { forward, started: now });
        self.pull = 0.0;
    }

    /// Everything at rest on the page shown.
    pub(super) fn rest(&mut self) {
        *self = Pager::default();
    }
}

fn progress(started: Instant, length: Duration, now: Instant) -> f32 {
    (now.saturating_duration_since(started).as_secs_f32() / length.as_secs_f32()).clamp(0.0, 1.0)
}

/// Quick at first and gentle into place: what a thing let go of does.
fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// A position pulled past the first or the last page gives less and less
/// the further it goes, and never a whole page.
fn within(position: f32, count: usize) -> f32 {
    let last = count.saturating_sub(1) as f32;
    let give = |over: f32| 1.0 - 1.0 / (over * GIVE + 1.0);
    if position < 0.0 {
        -give(-position)
    } else if position > last {
        last + give(position - last)
    } else {
        position
    }
}

#[allow(clippy::float_cmp, reason = "the positions compared are exact by construction: a page's own index")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_follow_the_fingers_and_an_edge_gives_less_and_less() {
        let mut pager = Pager::default();
        let now = Instant::now();
        assert_eq!(pager.position(0, 2, now), 0.0);
        pager.follow(0.4);
        assert_eq!(pager.position(0, 2, now), 0.4, "between the pages: as far as the fingers");
        // From the last page, onward: there is nothing, so it gives.
        pager.follow(0.4);
        let past = pager.position(1, 2, now) - 1.0;
        assert!(past > 0.0 && past < 0.2, "{past}");
        pager.follow(5.0);
        assert!(pager.position(1, 2, now) < 2.0, "never a whole page");
        pager.follow(-0.4);
        assert!(pager.position(0, 2, now) < 0.0 && pager.position(0, 2, now) > -0.2);
    }

    #[test]
    fn a_slide_goes_from_where_the_pages_were_to_the_page_shown() {
        let mut pager = Pager::default();
        let now = Instant::now();
        pager.slide(0.3, now);
        assert_eq!(pager.position(1, 2, now), 0.3, "it starts where the fingers left it");
        let half = pager.position(1, 2, now + SLIDE / 2);
        assert!(half > 0.65 && half < 1.0, "past halfway at half the time: {half}");
        assert!(pager.moving(now + SLIDE / 2));
        assert!((pager.position(1, 2, now + SLIDE) - 1.0).abs() < 1e-6);
        assert!(!pager.moving(now + SLIDE));
        // Back, the same way: settling to the page it came from.
        pager.slide(0.3, now);
        assert!(pager.position(0, 2, now + SLIDE * 2).abs() < 1e-6);
    }

    #[test]
    fn a_bounce_goes_out_and_comes_back() {
        let mut pager = Pager::default();
        let now = Instant::now();
        pager.bounce(true, now);
        let out = pager.position(1, 2, now + BOUNCE / 2);
        assert!(out > 1.0 && out <= 1.0 + BOUNCE_REACH + f32::EPSILON, "{out}");
        assert!((pager.position(1, 2, now + BOUNCE) - 1.0).abs() < 1e-6, "back where it was");
        pager.bounce(false, now);
        assert!(pager.position(0, 2, now + BOUNCE / 2) < 0.0);
        pager.rest();
        assert!(!pager.moving(now));
    }
}
