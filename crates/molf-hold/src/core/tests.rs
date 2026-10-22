//! The core with a fake clock and a daemon played by the test: the orders
//! of events that live processes produce only by luck.

use super::*;

/// Time as the test moves it.
struct Clock(Instant);

impl Clock {
    fn new() -> Self {
        Self(Instant::now())
    }

    fn now(&self) -> Instant {
        self.0
    }

    fn advance(&mut self, by: Duration) -> Instant {
        self.0 += by;
        self.0
    }
}

/// A daemon's end: what the core queued, read as the daemon would.
struct Daemon {
    frames: FrameReader,
}

impl Daemon {
    fn new() -> Self {
        Self { frames: FrameReader::new(wire::MAX_FRAME) }
    }

    /// Takes up to `limit` queued bytes and returns the whole frames among
    /// them.
    fn read(&mut self, core: &mut Core, limit: usize, now: Instant) -> Vec<(u8, Vec<u8>)> {
        let pending = core.pending_out();
        let count = pending.len().min(limit);
        self.frames.push(&pending[..count]);
        core.wrote(count, now);
        let mut frames = Vec::new();
        while let Some((tag, payload)) = self.frames.next_frame().unwrap() {
            frames.push((tag, payload.to_vec()));
        }
        frames
    }

    fn read_all(&mut self, core: &mut Core, now: Instant) -> Vec<(u8, Vec<u8>)> {
        self.read(core, usize::MAX, now)
    }
}

fn out_bytes(frames: &[(u8, Vec<u8>)]) -> Vec<u8> {
    frames.iter().filter(|(tag, _)| *tag == wire::OUT).flat_map(|(_, payload)| payload.clone()).collect()
}

fn tags(frames: &[(u8, Vec<u8>)]) -> Vec<u8> {
    frames.iter().map(|(tag, _)| *tag).collect()
}

fn small() -> Config {
    Config { tail_cap: 64, outbox_cap: 32, out_chunk: 4, ..Config::default() }
}

#[test]
fn a_new_daemon_gets_the_tail_in_chunks_and_then_live_output() {
    let clock = Clock::new();
    let mut core = Core::new(small(), 9, 42, clock.now());
    core.output(b"0123456789", clock.now());
    let hello = core.connected(clock.now());
    assert_eq!((hello.id, hello.child, hello.base, hello.end, hello.exit, hello.lost), (9, 42, 0, 10, None, false));
    let mut daemon = Daemon::new();
    let frames = daemon.read_all(&mut core, clock.now());
    assert_eq!(tags(&frames), [wire::KEPT, wire::OUT, wire::OUT, wire::OUT]);
    assert!(frames.iter().skip(1).all(|(_, payload)| payload.len() <= 4));
    core.output(b"x", clock.now());
    let frames = daemon.read_all(&mut core, clock.now());
    assert_eq!(frames, [(wire::OUT, b"x".to_vec())]);
}

/// A daemon that checkpoints and leaves just as the next one connects: the
/// shell delivers the first one's bytes before the second is greeted, and
/// the second gets the snapshot — not the output it covers again.
#[test]
fn the_last_checkpoint_of_a_daemon_reaches_the_next() {
    let clock = Clock::new();
    let mut core = Core::new(Config::default(), 1, 2, clock.now());
    core.connected(clock.now());
    core.output(b"before|after", clock.now());
    let mut last = wire::checkpoint(7, b"SNAP");
    last.extend(wire::frame(wire::NOTE, b"the note"));
    // Half a frame was on its way when the daemon died: it means nothing.
    last.extend(&wire::frame(wire::NOTE, b"never whole")[..6]);
    core.received(&last, clock.now()).unwrap();
    core.disconnected(clock.now());
    let hello = core.connected(clock.now());
    assert_eq!((hello.base, hello.end, hello.lost), (7, 12, false));
    let frames = Daemon::new().read_all(&mut core, clock.now());
    let (snapshot, note) = wire::split_kept(&frames[0].1).unwrap();
    assert_eq!((snapshot, note), (&b"SNAP"[..], &b"the note"[..]));
    assert_eq!(out_bytes(&frames), b"after");
}

#[test]
fn a_checkpoint_outside_the_tail_is_left_alone() {
    let clock = Clock::new();
    let mut core = Core::new(Config::default(), 1, 2, clock.now());
    core.connected(clock.now());
    core.output(b"abc", clock.now());
    core.received(&wire::checkpoint(4, b"FUTURE"), clock.now()).unwrap();
    core.disconnected(clock.now());
    let hello = core.connected(clock.now());
    assert_eq!((hello.base, hello.end), (0, 3));
}

/// The program's last output waits under backpressure; the drain after its
/// exit waits with it, and nothing it printed is lost.
#[test]
fn backpressure_holds_the_drain_after_exit() {
    let mut clock = Clock::new();
    let mut core = Core::new(Config { outbox_cap: 16, ..Config::default() }, 1, 2, clock.now());
    let mut daemon = Daemon::new();
    core.connected(clock.now());
    daemon.read_all(&mut core, clock.now());
    core.output(&[b'a'; 20], clock.now());
    assert!(!core.wants_read(), "the daemon is behind");
    core.program_exited(0, clock.now());
    assert_eq!(core.next_deadline(), None, "no drain while nothing can be read");
    let now = clock.advance(Duration::from_secs(1));
    core.tick(now);
    assert!(!core.is_finished());
    daemon.read_all(&mut core, now);
    assert!(core.wants_read());
    assert_eq!(core.next_deadline(), Some(now + Duration::from_millis(200)));
    let now = clock.advance(Duration::from_millis(150));
    core.output(b"last words", now);
    core.tick(now);
    assert!(!core.is_finished());
    let now = clock.advance(Duration::from_millis(50));
    core.tick(now);
    assert!(core.is_finished());
    assert_eq!(core.take_effects(), [Effect::CloseTerminal]);
    let frames = daemon.read_all(&mut core, now);
    assert_eq!(frames.last().unwrap(), &(wire::EXIT, 0i32.to_le_bytes().to_vec()));
    assert!(out_bytes(&frames).ends_with(b"last words"));
}

/// The terminal's end after the exit is the end of output: no drain.
#[test]
fn the_terminals_end_finishes_at_once() {
    let clock = Clock::new();
    let mut core = Core::new(Config::default(), 1, 2, clock.now());
    core.program_exited(256, clock.now());
    assert!(!core.is_finished());
    core.terminal_closed(clock.now());
    assert!(core.is_finished());
    assert_eq!(core.next_deadline().map(|at| at > clock.now()), Some(true), "only the birth deadline");
    assert!(core.take_effects().is_empty());
    let hello = core.connected(clock.now());
    assert_eq!(hello.exit, Some(256));
    let frames = Daemon::new().read_all(&mut core, clock.now());
    assert!(!tags(&frames).contains(&wire::EXIT), "the exit came in the hello");
    core.received(&wire::frame(wire::RELEASE, &[]), clock.now()).unwrap();
    assert!(core.done());
}

/// With a daemon that does not checkpoint, the tail stays at its cap by
/// losing its oldest bytes, and the next daemon is told; a checkpoint
/// covers the gap again.
#[test]
fn a_tail_at_its_cap_with_a_daemon_loses_the_oldest_and_says_so() {
    let clock = Clock::new();
    let mut core = Core::new(Config { tail_cap: 8, ..small() }, 1, 2, clock.now());
    let mut daemon = Daemon::new();
    core.connected(clock.now());
    for _ in 0..5 {
        core.output(b"abcd", clock.now());
        daemon.read_all(&mut core, clock.now());
    }
    core.disconnected(clock.now());
    let hello = core.connected(clock.now());
    assert_eq!((hello.base, hello.end, hello.lost), (12, 20, true));
    let mut daemon = Daemon::new();
    assert_eq!(out_bytes(&daemon.read_all(&mut core, clock.now())), b"abcdabcd");
    core.received(&wire::checkpoint(20, b"S"), clock.now()).unwrap();
    core.disconnected(clock.now());
    let hello = core.connected(clock.now());
    assert_eq!((hello.base, hello.lost), (20, false));
}

/// Without a daemon nothing is dropped: reading stops at the cap and the
/// program waits.
#[test]
fn a_tail_at_its_cap_without_a_daemon_stops_reading() {
    let clock = Clock::new();
    let mut core = Core::new(Config { tail_cap: 8, ..small() }, 1, 2, clock.now());
    core.output(b"abcdefgh", clock.now());
    assert!(!core.wants_read());
    let hello = core.connected(clock.now());
    assert_eq!((hello.base, hello.end, hello.lost), (0, 8, false));
}

/// A holder nobody connected to hangs its session up and leaves.
#[test]
fn nobody_coming_hangs_up_at_the_birth_deadline() {
    let mut clock = Clock::new();
    let mut core = Core::new(Config::default(), 1, 2, clock.now());
    assert_eq!(core.next_deadline(), Some(clock.now() + Duration::from_secs(60)));
    core.tick(clock.advance(Duration::from_secs(59)));
    assert!(core.take_effects().is_empty() && !core.done());
    core.tick(clock.advance(Duration::from_secs(1)));
    assert_eq!(core.take_effects(), [Effect::HangUp]);
    assert!(core.done());
    assert!(!core.ever_connected());
}

#[test]
fn a_connection_ends_the_birth_deadline_for_good() {
    let mut clock = Clock::new();
    let mut core = Core::new(Config::default(), 1, 2, clock.now());
    core.connected(clock.now());
    core.disconnected(clock.now());
    assert_eq!(core.next_deadline(), None);
    core.tick(clock.advance(Duration::from_secs(3600)));
    assert!(core.take_effects().is_empty() && !core.done());
}

/// Hung up, and the daemon gone without waiting for the end: on Unix the
/// holder leaves, and the master closing is the hangup the program cannot
/// ignore.
#[test]
fn a_hangup_whose_daemon_left_ends_the_holder() {
    let clock = Clock::new();
    let mut core = Core::new(Config::default(), 1, 2, clock.now());
    core.connected(clock.now());
    core.received(&wire::frame(wire::HANGUP, &[]), clock.now()).unwrap();
    core.received(&wire::frame(wire::HANGUP, &[]), clock.now()).unwrap();
    assert_eq!(core.take_effects(), [Effect::HangUp], "once");
    assert!(!core.done(), "the daemon waits for the exit");
    core.disconnected(clock.now());
    assert!(core.done());
}

/// Hung up with the daemon there: the holder goes once the exit is
/// written, not before.
#[test]
fn a_hangup_ends_the_holder_once_the_exit_is_told() {
    let clock = Clock::new();
    let mut core = Core::new(Config::default(), 1, 2, clock.now());
    let mut daemon = Daemon::new();
    core.connected(clock.now());
    core.hang_up(clock.now());
    core.program_exited(1, clock.now());
    core.terminal_closed(clock.now());
    assert!(!core.done(), "the exit is still queued");
    let frames = daemon.read(&mut core, 3, clock.now());
    assert!(frames.is_empty() && !core.done());
    daemon.read_all(&mut core, clock.now());
    assert!(core.done());
}

/// Windows: the console closes at the hangup, and what is still in the
/// session after the grace is ended; a second later the holder gives up on
/// the rest.
#[test]
fn the_grace_after_a_hangup_ends_the_stragglers() {
    let mut clock = Clock::new();
    let config = Config { hangup_grace: Some(Duration::from_secs(5)), ..Config::default() };
    let mut core = Core::new(config, 1, 2, clock.now());
    core.connected(clock.now());
    core.received(&wire::frame(wire::HANGUP, &[]), clock.now()).unwrap();
    assert_eq!(core.take_effects(), [Effect::HangUp]);
    core.disconnected(clock.now());
    assert!(!core.done(), "the grace runs first");
    assert_eq!(core.next_deadline(), Some(clock.now() + Duration::from_secs(5)));
    core.tick(clock.advance(Duration::from_secs(5)));
    assert_eq!(core.take_effects(), [Effect::EndStragglers]);
    assert!(!core.done(), "a second for the program to go");
    core.tick(clock.advance(Duration::from_secs(1)));
    assert!(core.done());
}

#[test]
fn a_session_empty_before_the_grace_ends_it_early() {
    let clock = Clock::new();
    let config = Config { hangup_grace: Some(Duration::from_secs(5)), ..Config::default() };
    let mut core = Core::new(config, 1, 2, clock.now());
    let mut daemon = Daemon::new();
    core.connected(clock.now());
    core.hang_up(clock.now());
    core.program_exited(0, clock.now());
    core.terminal_closed(clock.now());
    daemon.read_all(&mut core, clock.now());
    assert!(!core.done(), "something may still be in the session");
    core.nothing_left(clock.now());
    assert!(core.done());
}

#[test]
fn input_and_size_are_the_shells_to_apply() {
    let clock = Clock::new();
    let mut core = Core::new(Config::default(), 1, 2, clock.now());
    core.connected(clock.now());
    let mut bytes = wire::frame(wire::INPUT, b"ls\r");
    bytes.extend(wire::resize(100, 30));
    bytes.extend(wire::frame(99, b"a later daemon's"));
    core.received(&bytes, clock.now()).unwrap();
    assert_eq!(core.take_effects(), [Effect::Input(b"ls\r".to_vec()), Effect::Resize(100, 30)]);
}

/// A broken frame is an error; what came before it counts.
#[test]
fn a_broken_frame_is_an_error_after_what_came_before() {
    let clock = Clock::new();
    let mut core = Core::new(Config::default(), 1, 2, clock.now());
    core.connected(clock.now());
    let mut bytes = wire::frame(wire::NOTE, b"kept");
    bytes.extend(wire::frame(wire::RESIZE, &[1, 0, 2]));
    assert_eq!(core.received(&bytes, clock.now()), Err(Protocol::Short { tag: wire::RESIZE }));
    assert_eq!(
        core.received(&wire::frame(wire::CHECKPOINT, &[0; 7]), clock.now()),
        Err(Protocol::Short { tag: wire::CHECKPOINT })
    );
    core.disconnected(clock.now());
    core.connected(clock.now());
    let mut daemon = Daemon::new();
    let frames = daemon.read_all(&mut core, clock.now());
    assert_eq!(wire::split_kept(&frames[0].1).unwrap().1, b"kept");

    let mut core = Core::new(Config { max_frame: 16, ..Config::default() }, 1, 2, clock.now());
    core.connected(clock.now());
    assert_eq!(
        core.received(&[wire::NOTE, 17, 0, 0, 0], clock.now()),
        Err(Protocol::TooLong { tag: wire::NOTE, len: 17 })
    );
}

/// xorshift: a seed in the failure message is the whole reproduction.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

/// The program's output: byte `i` is a function of `i`, so where a byte
/// came from is readable off the byte.
fn produced(at: u64) -> u8 {
    (at % 251) as u8
}

/// What one connected daemon has seen so far.
struct Seen {
    daemon: Daemon,
    /// The next offset it expects.
    at: u64,
    exits: usize,
    exit_in_hello: bool,
}

/// Any interleaving of output, connections, partial writes, checkpoints,
/// the exit and time: every daemon sees each byte from its hello's `base`
/// on exactly once and in order; a hello without `lost` has a snapshot
/// that ends exactly at `base`; the exit is told once per daemon at most;
/// and once the program is over and drained, the daemon there has it all.
#[test]
fn any_interleaving_keeps_every_byte_or_says_it_lost_some() {
    for seed in 1..=300u64 {
        run_interleaving(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    }
}

fn run_interleaving(seed: u64) {
    let mut random = Random(seed);
    let mut clock = Clock::new();
    let config = Config { tail_cap: 64, outbox_cap: 32, out_chunk: 7, ..Config::default() };
    let mut core = Core::new(config, 1, 2, clock.now());
    let mut total: u64 = 0;
    let mut seen: Option<Seen> = None;
    let mut exited = false;
    for step in 0..400 {
        let now = clock.now();
        match random.below(9) {
            0 | 1 if core.wants_read() => {
                let count = 1 + random.below(40);
                let bytes: Vec<u8> = (total..total + count).map(produced).collect();
                core.output(&bytes, now);
                total += count;
            }
            2 => {
                if seen.is_some() {
                    core.disconnected(now);
                }
                let hello = core.connected(now);
                assert_eq!(hello.end, total, "seed {seed} step {step}");
                let mut daemon = Daemon::new();
                let frames = daemon.read(&mut core, 0, now);
                assert!(frames.is_empty());
                seen = Some(Seen { daemon, at: hello.base, exits: 0, exit_in_hello: hello.exit.is_some() });
                // The snapshot names the offset it covers to.
                let kept = Daemon::new().read_all(&mut clone_queue(&core), now);
                let (snapshot, _) = wire::split_kept(&kept[0].1).unwrap();
                let covered: u64 = std::str::from_utf8(snapshot).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
                if hello.lost {
                    assert!(covered < hello.base, "seed {seed} step {step}: lost, yet nothing missing");
                } else {
                    assert_eq!(covered, hello.base, "seed {seed} step {step}: a gap without `lost`");
                }
            }
            3 if seen.is_some() => {
                core.disconnected(now);
                seen = None;
            }
            4 | 5 => {
                if let Some(daemon) = &mut seen {
                    let limit = random.below(60) as usize;
                    for (tag, payload) in daemon.daemon.read(&mut core, limit, now) {
                        match tag {
                            wire::OUT => {
                                for byte in payload {
                                    assert_eq!(byte, produced(daemon.at), "seed {seed} step {step} at {}", daemon.at);
                                    daemon.at += 1;
                                }
                            }
                            wire::EXIT => daemon.exits += 1,
                            _ => {}
                        }
                    }
                    assert!(daemon.exits + daemon.exit_in_hello as usize <= 1, "seed {seed}: the exit told twice");
                }
            }
            6 => {
                if let Some(daemon) = &seen
                    && random.below(2) == 0
                {
                    let at = daemon.at;
                    core.received(&wire::checkpoint(at, at.to_string().as_bytes()), now).unwrap();
                }
            }
            7 if !exited && random.below(8) == 0 => {
                core.program_exited(0, now);
                exited = true;
            }
            _ => {
                let now = clock.advance(Duration::from_millis(random.below(120)));
                core.tick(now);
                core.take_effects();
            }
        }
    }
    // The end: a daemon that reads everything, and time for the drain.
    if !exited {
        core.program_exited(0, clock.now());
    }
    if seen.is_none() {
        let hello = core.connected(clock.now());
        seen = Some(Seen { daemon: Daemon::new(), at: hello.base, exits: 0, exit_in_hello: hello.exit.is_some() });
    }
    let daemon = seen.as_mut().unwrap();
    for _ in 0..100 {
        let now = clock.advance(Duration::from_millis(50));
        for (tag, payload) in daemon.daemon.read_all(&mut core, now) {
            match tag {
                wire::OUT => daemon.at += payload.len() as u64,
                wire::EXIT => daemon.exits += 1,
                _ => {}
            }
        }
        core.tick(now);
    }
    assert!(core.is_finished(), "seed {seed}: never finished");
    assert_eq!(daemon.at, total, "seed {seed}: the last daemon is missing output");
    assert_eq!(daemon.exits + daemon.exit_in_hello as usize, 1, "seed {seed}: the exit not told once");
}

/// A copy of what the core just queued for a new daemon, read without
/// taking it from the daemon the test plays.
fn clone_queue(core: &Core) -> Core {
    let mut copy = Core::new(Config::default(), 0, 0, Instant::now());
    copy.connection = Some(Connection {
        inbox: FrameReader::new(0),
        outbox: Outbox { bytes: core.pending_out().to_vec(), at: 0 },
        exit_sent: true,
    });
    copy
}
