//! How much bulk — pieces of a file, of a recording — may be on its way to
//! the other side and not yet answered (D359, D360).
//!
//! Everything a side says goes down one connection, and what is written
//! cannot be overtaken: a keystroke waits behind every byte sent before it
//! that the link has not carried yet. Writing until the socket refuses is
//! no bound — `ssh` takes two megabytes off our hands (its channel window)
//! before its link has carried any of them. So the bound is on what the
//! other side has not answered, and it is counted in time, not in bytes:
//! as much as the link carries in one round trip, plus [`TARGET`] more
//! waiting in front of it. That much is what a keystroke typed now may
//! wait behind.
//!
//! Every piece is answered already, so its round trip is measured for
//! free. A piece sent with `flying` bytes unanswered and answered after
//! `rtt` says the link carries `flying / rtt`; the round trip of a piece
//! sent into a quiet link says what the path costs with nothing queued. The window
//! is the one multiplied by the other plus the target — which grows while
//! nothing queues and settles where the queue is the target. It is LEDBAT's
//! idea (RFC 6817: a target of queueing delay over a base delay) with the
//! rate read off the answers as BBR reads it off acknowledgements.
//!
//! The path's cost is forgotten after a while ([`AGE`]), as both of those
//! forget theirs: a phone that walked from Wi-Fi to a cell, an `ssh` whose
//! route changed, keep the connection and get another path. Kept for ever,
//! a path that grew longer would read as a queue and hold the window at
//! one piece for good. And it cannot be re-learned from pieces that queue
//! behind each other — their round trips hold the very queue the window
//! keeps, so each reading would come out a target longer than the last.
//! Hence the pause: when the cost is due again and no piece has met a
//! quiet link lately, nothing more is sent until the queue has drained —
//! until no more is unanswered than half of what the path itself holds —
//! and the piece sent then is the reading (BBR's ProbeRTT, for the same
//! reason). The pause is about the target and half a round trip, every
//! [`AGE`]; the window stays, so what follows it is one burst, and for
//! that moment a keystroke may wait half a round trip longer than the
//! target.
//!
//! A piece's answer comes after the other side dealt with it — the daemon
//! wrote it to its disk — so a slow disk reads as a slow link. That only
//! shrinks the window, and rightly: what the other side has not taken is
//! what the next keystroke waits behind, whoever is slow.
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

/// How long a reading of the path's cost is believed before a fresh one is
/// wanted; it is dropped after twice this. BBR keeps its for ten seconds
/// too. Shorter, and the pause that takes a fresh reading — one round trip
/// with a single piece flying — costs a slow link more than a few percent
/// of a file's time; longer, and a path that changed holds the old window
/// for that much longer.
pub const AGE: Duration = Duration::from_secs(10);

struct Flight {
    bytes: usize,
    sent: Instant,
    /// Unanswered bytes once this piece was sent, itself included: what its
    /// answer waited behind.
    flying: usize,
    /// A whole piece sent into a quiet link: its round trip is the path's.
    reading: bool,
}

pub struct Pace {
    window: usize,
    in_flight: usize,
    flights: HashMap<u32, Flight>,
    /// The quickest round trip of a whole piece sent into a quiet link, in
    /// this stretch of [`AGE`] and in the one before: the path with
    /// nothing queued. Two stretches bound what is remembered and still
    /// leave a reading in hand while the next is taken.
    ///
    /// Of whole pieces only: a round trip is the path and the time the
    /// link takes to carry the piece, and at a megabit a second the second
    /// is three times the first. The few bytes that end a file come back
    /// in the path alone; taken for the cost, they made every whole piece
    /// after them look queued.
    path: [Option<Duration>; 2],
    /// When this stretch began.
    since: Option<Instant>,
    /// When a piece was last sent or answered.
    active: Option<Instant>,
    /// Readings on their way: one is enough to stop pausing for.
    readings: usize,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            window: PIECE,
            in_flight: 0,
            flights: HashMap::new(),
            path: [None; 2],
            since: None,
            active: None,
            readings: 0,
        }
    }
}

impl Pace {
    /// Whether another piece may go at `now`. One always may when none is
    /// flying.
    pub fn room(&self, now: Instant) -> bool {
        // The path's cost is wanted afresh: this stretch is over, no piece
        // of it met a quiet link, and none that will is on its way.
        let due = self.path[0].is_none()
            && self.readings == 0
            && self.since.is_some_and(|since| now.saturating_duration_since(since) >= AGE);
        if due { self.in_flight <= self.quiet() } else { self.in_flight < self.window }
    }

    /// The path's cost as it is known.
    fn known(&self) -> Option<Duration> {
        self.path.iter().flatten().min().copied()
    }

    /// With no more than this unanswered, nothing waits at the link: half
    /// of what the path itself holds — the window without its queue — so
    /// that a path somewhat shorter than is known still reads true. None,
    /// while nothing is known.
    fn quiet(&self) -> usize {
        self.known()
            .map_or(0, |path| (self.window as f64 * path.as_secs_f64() / (path + TARGET).as_secs_f64() / 2.0) as usize)
    }

    /// The stretch ends when its time is up, by the clock alone: a
    /// reading taken early in it is as old as the stretch when it ends.
    fn turn(&mut self, now: Instant) {
        let idle = now.saturating_duration_since(self.active.replace(now).unwrap_or(now));
        let age = now.saturating_duration_since(*self.since.get_or_insert(now));
        if idle >= AGE * 2 {
            // Nothing was sent or answered for so long that what is known
            // is of another time: the link is met anew.
            self.path = [None; 2];
            self.window = PIECE;
            self.since = Some(now);
        } else if age >= AGE && self.path[0].is_some() {
            self.path = [None, self.path[0]];
            self.since = Some(now);
        }
    }

    /// The piece of call `id` goes on the wire.
    pub fn sent(&mut self, id: u32, bytes: usize, now: Instant) {
        self.turn(now);
        let reading = bytes >= PIECE && self.in_flight <= self.quiet();
        self.readings += usize::from(reading);
        self.in_flight += bytes;
        self.flights.insert(id, Flight { bytes, sent: now, flying: self.in_flight, reading });
    }

    /// Call `id` was answered. Not a piece's — nothing happens.
    pub fn answered(&mut self, id: u32, now: Instant) {
        let Some(flight) = self.flights.remove(&id) else { return };
        self.in_flight -= flight.bytes;
        let rtt = now.saturating_duration_since(flight.sent).max(Duration::from_micros(1));
        self.turn(now);
        if flight.reading {
            self.readings -= 1;
            self.path[0] = Some(self.path[0].map_or(rtt, |path| path.min(rtt)));
        }
        // Nothing to compare with until a piece has met a quiet link.
        let Some(path) = self.known() else { return };
        let allowed = path + TARGET;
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

    /// A link with a sender that keeps the window full: the pieces queue at
    /// the link one behind another, and each answer comes a delay after its
    /// piece got through. The clock is the link's own; nothing sleeps.
    struct Link {
        pace: Pace,
        now: Instant,
        free: Instant,
        /// (When the answer arrives, the call).
        answers: std::collections::VecDeque<(Instant, u32)>,
        id: u32,
    }

    /// What a stretch of sending came to.
    struct Went {
        window: usize,
        /// The longest a piece waited at the link before it was carried.
        waited: Duration,
        /// Of what the link could have carried in the time.
        used: f64,
    }

    impl Link {
        fn new() -> Self {
            let now = Instant::now();
            Self { pace: Pace::default(), now, free: now, answers: Default::default(), id: 0 }
        }

        /// `seconds` of a link that carries `rate` bytes a second and takes
        /// `delay` each way.
        fn go(&mut self, rate: f64, delay: Duration, seconds: f64) -> Went {
            let start = self.now;
            let (mut waited, mut carried) = (Duration::ZERO, 0usize);
            while self.now.duration_since(start).as_secs_f64() < seconds {
                while self.pace.room(self.now) {
                    self.id += 1;
                    self.pace.sent(self.id, PIECE, self.now);
                    let at_link = self.now + delay;
                    waited = waited.max(self.free.saturating_duration_since(at_link));
                    self.free = self.free.max(at_link) + Duration::from_secs_f64(PIECE as f64 / rate);
                    self.answers.push_back((self.free + delay, self.id));
                }
                let (at, id) = self.answers.pop_front().expect("a piece is flying");
                self.now = self.now.max(at);
                self.pace.answered(id, self.now);
                carried += PIECE;
            }
            let used = carried as f64 / (rate * self.now.duration_since(start).as_secs_f64());
            Went { window: self.pace.window(), waited, used }
        }
    }

    fn ideal(rate: f64, delay: Duration) -> f64 {
        rate * (2.0 * delay.as_secs_f64() + PIECE as f64 / rate + TARGET.as_secs_f64())
    }

    fn near(window: usize, ideal: f64) -> bool {
        (window as f64) > ideal * 0.6 && (window as f64) < ideal * 1.5 + PIECE as f64
    }

    const LINKS: [(f64, u64); 4] = [(125_000.0, 20), (1_250_000.0, 20), (1_250_000.0, 100), (125_000.0, 300)];

    /// Over minutes too: the path's cost is taken afresh every [`AGE`], and
    /// a reading taken behind the window's own queue would open the window
    /// by a target each time.
    #[test]
    fn the_window_is_what_the_link_carries_in_a_round_trip_and_the_target() {
        for (rate, delay_ms) in LINKS {
            let delay = Duration::from_millis(delay_ms);
            for seconds in [30.0, 300.0] {
                let went = Link::new().go(rate, delay, seconds);
                assert!(
                    near(went.window, ideal(rate, delay)),
                    "{rate} B/s, {delay_ms} ms, {seconds} s: a window of {}, {} would be exact",
                    went.window,
                    ideal(rate, delay)
                );
            }
        }
    }

    #[test]
    fn a_piece_waits_at_the_link_about_the_target_and_no_longer() {
        for (rate, delay_ms) in LINKS {
            let delay = Duration::from_millis(delay_ms);
            let went = Link::new().go(rate, delay, 300.0);
            // The target and the piece being carried when it came — and,
            // for the burst after the pause that reads the path, half a
            // round trip.
            let bound = TARGET * 2 + delay + Duration::from_secs_f64(3.0 * PIECE as f64 / rate);
            assert!(went.waited < bound, "{rate} B/s, {delay_ms} ms: a piece waited {:?}", went.waited);
        }
    }

    /// The pause that takes the path's cost afresh is half a round trip in
    /// ten seconds, not a tax on the file.
    #[test]
    fn the_link_is_used() {
        for (rate, delay_ms) in LINKS {
            let went = Link::new().go(rate, Duration::from_millis(delay_ms), 300.0);
            assert!(went.used > 0.9, "{rate} B/s, {delay_ms} ms: {:.0}% of the link", went.used * 100.0);
        }
    }

    /// A phone that left Wi-Fi, a route that changed: the round trip grows
    /// fivefold on the same connection. Remembered for ever, the old path
    /// made every piece look queued and the window stayed at one piece.
    #[test]
    fn a_path_that_grew_longer_is_learned_again() {
        let (rate, short, long) = (1_250_000.0, Duration::from_millis(20), Duration::from_millis(100));
        let mut link = Link::new();
        link.go(rate, short, 30.0);
        let went = link.go(rate, long, 3.0 * AGE.as_secs_f64());
        assert!(near(went.window, ideal(rate, long)), "{} of {}", went.window, ideal(rate, long));
        assert!(link.go(rate, long, 60.0).used > 0.9);
    }

    /// And one that grew shorter: the window comes down to it, so the
    /// queue is the target again and not what the long path allowed.
    #[test]
    fn a_path_that_grew_shorter_is_learned_again() {
        let (rate, short, long) = (1_250_000.0, Duration::from_millis(20), Duration::from_millis(100));
        let mut link = Link::new();
        link.go(rate, long, 30.0);
        link.go(rate, short, 3.0 * AGE.as_secs_f64());
        let went = link.go(rate, short, 60.0);
        assert!(near(went.window, ideal(rate, short)), "{} of {}", went.window, ideal(rate, short));
        assert!(went.waited < TARGET * 2 + short + Duration::from_millis(40), "{:?}", went.waited);
    }

    /// A small file first — one piece of a few bytes, back in the path's
    /// own time — and then a big one: the window opens as if the small one
    /// had not been.
    #[test]
    fn a_small_piece_does_not_set_the_cost_of_the_path() {
        for (rate, delay_ms) in [(125_000.0, 20), (125_000.0, 100), (1_250_000.0, 20)] {
            let delay = Duration::from_millis(delay_ms);
            let mut link = Link::new();
            link.pace.sent(0, 100, link.now);
            link.now += delay * 2;
            link.pace.answered(0, link.now);
            link.free = link.now;
            let after_small = link.go(rate, delay, 30.0).window;
            let alone = Link::new().go(rate, delay, 30.0).window;
            assert_eq!(after_small, alone, "{rate} B/s, {delay_ms} ms");
            assert!(alone > PIECE, "{rate} B/s, {delay_ms} ms: {alone}");
        }
    }

    #[test]
    fn a_fast_link_is_given_all_there_is() {
        let went = Link::new().go(125_000_000.0, Duration::from_millis(10), 5.0);
        assert_eq!(went.window, MOST);
    }

    /// After an hour of nothing the link is met anew: one piece, not the
    /// megabyte it took an hour ago.
    #[test]
    fn what_was_learned_long_ago_is_not_trusted() {
        let mut link = Link::new();
        assert_eq!(link.go(125_000_000.0, Duration::from_millis(10), 5.0).window, MOST);
        while let Some((at, id)) = link.answers.pop_front() {
            link.now = link.now.max(at);
            link.pace.answered(id, link.now);
        }
        link.now += Duration::from_secs(3600);
        assert!(link.pace.room(link.now));
        link.pace.sent(u32::MAX, PIECE, link.now);
        assert_eq!(link.pace.window(), PIECE);
        assert!(!link.pace.room(link.now), "one piece, as on a link never seen");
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
        let now = Instant::now();
        pace.answered(7, now);
        assert!(pace.room(now));
        assert_eq!(pace.window(), PIECE);
    }
}
