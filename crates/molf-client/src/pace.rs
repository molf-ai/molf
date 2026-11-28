//! How much bulk — pieces of a file, of a recording — may be on its way to
//! the daemon and not yet answered (D359).
//!
//! Everything a client says goes down one connection, and what is written
//! cannot be overtaken: a keystroke waits behind every byte sent before it
//! that the link has not carried yet. Writing until the socket refuses is
//! no bound — `ssh` takes two megabytes off our hands before its link has
//! carried any of them. So the bound is on what the daemon has not
//! answered, and it is counted in time, not in bytes: as much as the link
//! carries in one round trip, plus [`TARGET`] more waiting in front of it.
//! That much is what a keystroke typed now may wait behind.
//!
//! The daemon answers every piece already, so the round trip of a piece is
//! measured for free. A piece sent with `flying` bytes unanswered and
//! answered after `rtt` says the link carries `flying / rtt`; the quickest
//! round trip seen says what the path costs with nothing queued. The window
//! is the one multiplied by the other plus the target — which grows while
//! nothing queues (the round trip stays the quickest) and settles where
//! the queue is the target.
//!
//! A piece's answer comes after the daemon wrote it to its disk, so a slow
//! disk reads as a slow link. That only shrinks the window, and rightly:
//! what the daemon has not taken is what the next keystroke waits behind,
//! whoever is slow.
//!
//! Time comes in as an argument: the connection's thread reads the clock.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// One piece of bulk: what a keystroke typed while it is being written
/// cannot overtake, and the least the window ever is. HTTP/2 cuts at the
/// same size for the same reason; at a megabit a second it is an eighth of
/// a second.
pub const PIECE: usize = 16 * 1024;

/// How long bulk may hold up a keystroke: the queue the window is sized to
/// keep in front of the link. Under what a person feels as lag while
/// typing; much less would leave a link idle whenever an answer is late.
pub const TARGET: Duration = Duration::from_millis(100);

/// The most the window grows to, whatever the link: what a sender holds in
/// memory per upload too (`upload::send`). A link that carries more than
/// this in a round trip plus the target is not one a file is felt on.
pub const MOST: usize = 1024 * 1024;

struct Flight {
    bytes: usize,
    sent: Instant,
    /// Unanswered bytes once this piece was sent, itself included: what its
    /// answer waited behind.
    flying: usize,
}

pub struct Pace {
    window: usize,
    in_flight: usize,
    flights: HashMap<u32, Flight>,
    /// The quickest answer to a whole piece on this connection: the path
    /// with nothing queued. A minimum, so one lucky piece sets it and a
    /// queue never does. Of whole pieces only: a round trip is the path
    /// and the time the link takes to carry the piece, and at a megabit a
    /// second the second is three times the first. The few bytes that end a
    /// file come back in the path alone; taken for the quickest, they made
    /// every whole piece after them look queued, and the window stayed at
    /// one piece for the rest of the connection.
    quickest: Option<Duration>,
}

impl Default for Pace {
    fn default() -> Self {
        Self { window: PIECE, in_flight: 0, flights: HashMap::new(), quickest: None }
    }
}

impl Pace {
    /// Whether another piece may go. One always may when none is flying.
    pub fn room(&self) -> bool {
        self.in_flight < self.window
    }

    /// The piece of call `id` went on the wire.
    pub fn sent(&mut self, id: u32, bytes: usize, now: Instant) {
        self.in_flight += bytes;
        self.flights.insert(id, Flight { bytes, sent: now, flying: self.in_flight });
    }

    /// Call `id` was answered. Not a piece's — nothing happens.
    pub fn answered(&mut self, id: u32, now: Instant) {
        let Some(flight) = self.flights.remove(&id) else { return };
        self.in_flight -= flight.bytes;
        let rtt = now.saturating_duration_since(flight.sent).max(Duration::from_micros(1));
        if flight.bytes >= PIECE {
            self.quickest = Some(self.quickest.map_or(rtt, |quickest| quickest.min(rtt)));
        }
        // Nothing to compare with until a whole piece has come back.
        let Some(quickest) = self.quickest else { return };
        let allowed = quickest + TARGET;
        // What the link carried in this round trip, stretched to the round
        // trip it may take.
        let fits = (flight.flying as f64 * allowed.as_secs_f64() / rtt.as_secs_f64()) as usize;
        self.window = if rtt > allowed {
            // A queue longer than the target: no more than the link showed
            // it carries.
            self.window.min(fits)
        } else {
            // No more than twice at a time: one quick answer says little.
            // And never down — few bytes were flying because few were
            // offered, which says nothing against the link.
            self.window.max(fits.min(self.window * 2))
        }
        .clamp(PIECE, MOST);
    }

    #[cfg(test)]
    fn window(&self) -> usize {
        self.window
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link that carries `rate` bytes a second and takes `delay` each
    /// way, with a sender that keeps the window full: the pieces queue at
    /// the link one behind another, and each answer comes a delay after its
    /// piece got through. Returns the window after `seconds`, and the
    /// longest a piece waited at the link.
    fn run(rate: f64, delay: Duration, seconds: f64) -> (usize, Duration) {
        run_on(Pace::default(), rate, delay, seconds)
    }

    fn run_on(mut pace: Pace, rate: f64, delay: Duration, seconds: f64) -> (usize, Duration) {
        let start = Instant::now();
        // (when the answer arrives, the call).
        let mut answers: std::collections::VecDeque<(Instant, u32)> = Default::default();
        let (mut now, mut link_free, mut id) = (start, start, 0u32);
        let mut longest = Duration::ZERO;
        while now.duration_since(start).as_secs_f64() < seconds {
            while pace.room() {
                id += 1;
                pace.sent(id, PIECE, now);
                let through = link_free.max(now + delay) + Duration::from_secs_f64(PIECE as f64 / rate);
                longest = longest.max(link_free.saturating_duration_since(now + delay));
                link_free = through;
                answers.push_back((through + delay, id));
            }
            let (at, id) = answers.pop_front().expect("a piece is flying");
            now = now.max(at);
            pace.answered(id, now);
        }
        (pace.window(), longest)
    }

    #[test]
    fn the_window_is_what_the_link_carries_in_a_round_trip_and_the_target() {
        for (rate, delay_ms) in [(125_000.0, 20), (1_250_000.0, 20), (1_250_000.0, 100), (125_000.0, 300)] {
            let delay = Duration::from_millis(delay_ms);
            let (window, _) = run(rate, delay, 30.0);
            let round_trip = 2.0 * delay.as_secs_f64() + PIECE as f64 / rate;
            let ideal = rate * (round_trip + TARGET.as_secs_f64());
            assert!(
                (window as f64) > ideal * 0.6 && (window as f64) < ideal * 1.5 + PIECE as f64,
                "{rate} B/s, {delay_ms} ms: a window of {window}, {ideal} would be exact"
            );
        }
    }

    #[test]
    fn a_piece_waits_at_the_link_about_the_target_and_no_longer() {
        for (rate, delay_ms) in [(125_000.0, 20), (1_250_000.0, 20), (1_250_000.0, 100)] {
            let (_, longest) = run(rate, Duration::from_millis(delay_ms), 30.0);
            // The target, and the piece being carried when it came.
            let bound = TARGET * 2 + Duration::from_secs_f64(2.0 * PIECE as f64 / rate);
            assert!(longest < bound, "{rate} B/s, {delay_ms} ms: a piece waited {longest:?}");
        }
    }

    /// A small file first — one piece of a few bytes, back in the path's
    /// own time — and then a big one: the window opens as if the small one
    /// had not been.
    #[test]
    fn a_small_piece_does_not_set_the_quickest_round_trip() {
        for (rate, delay_ms) in [(125_000.0, 20), (125_000.0, 100), (1_250_000.0, 20)] {
            let delay = Duration::from_millis(delay_ms);
            let mut pace = Pace::default();
            let now = Instant::now();
            pace.sent(0, 100, now);
            pace.answered(0, now + delay * 2);
            let (after_small, _) = run_on(pace, rate, delay, 30.0);
            let (alone, _) = run(rate, delay, 30.0);
            assert_eq!(after_small, alone, "{rate} B/s, {delay_ms} ms");
            assert!(alone > PIECE, "{rate} B/s, {delay_ms} ms: {alone}");
        }
    }

    #[test]
    fn a_fast_link_is_given_all_there_is() {
        let (window, _) = run(125_000_000.0, Duration::from_millis(10), 5.0);
        assert_eq!(window, MOST);
    }

    #[test]
    fn a_link_that_slows_down_is_given_less() {
        let start = Instant::now();
        let mut pace = Pace::default();
        let ms = Duration::from_millis;
        // Quick answers open the window.
        let mut now = start;
        for id in 0..8 {
            pace.sent(id, PIECE, now);
            now += ms(20);
            pace.answered(id, now);
        }
        let open = pace.window();
        assert!(open > PIECE * 4, "{open}");
        // The same piece now takes a second.
        pace.sent(100, PIECE, now);
        pace.answered(100, now + ms(1000));
        assert_eq!(pace.window(), PIECE);
    }

    #[test]
    fn few_bytes_flying_do_not_close_the_window() {
        let start = Instant::now();
        let mut pace = Pace::default();
        let mut now = start;
        for id in 0..8 {
            pace.sent(id, PIECE, now);
            now += Duration::from_millis(20);
            pace.answered(id, now);
        }
        let open = pace.window();
        // The last piece of a file, alone on the wire and quick.
        pace.sent(100, 10, now);
        pace.answered(100, now + Duration::from_millis(20));
        assert_eq!(pace.window(), open);
    }

    #[test]
    fn an_answer_to_another_call_changes_nothing() {
        let mut pace = Pace::default();
        pace.answered(7, Instant::now());
        assert!(pace.room());
        assert_eq!(pace.window(), PIECE);
    }
}
