//! The core's automata under random sequences of events, as the layout is
//! in `molf-layout/tests/model.rs`: what the scenarios in each module's own
//! tests promise one case at a time, held over every sequence a seed makes.
//!
//! - a line: news of a try that is over changes nothing and asks for
//!   nothing, whatever state the line is in;
//! - the person's order: a row keeps its place among the others whatever
//!   comes and goes, and lands where it was put;
//! - `computers`: the window's own writes are expected only until a reading
//!   shows them, or a write fails — after that the file is followed exactly;
//!   and a change made before the earlier ones are read back is laid over
//!   them and over the file as last read, so a write holds them all and
//!   the person's own save too;
//! - the list: a row changes place only with `Rows` of its computer, so a
//!   client that redraws a computer on `Rows` (the phone) misses no move.
//!
//! A failing seed prints its whole sequence; the generator is the layout's,
//! so a seed reproduces without a crate.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, SystemTime},
};

use molf_core::{
    computers::{self, Computer, Computers},
    line::{self, Attempt, Failure, Policy, Refusal, Timer},
    order::Order,
    sessions::{self, Sessions},
};
use molf_proto::{Lifecycle, SessionId, SessionInfo, Update, WirePath};

/// A small seeded generator: a failing seed reproduces without a crate.
struct Rng(u64);

impl Rng {
    fn seeded(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }
    fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
    fn pick<T: Clone>(&mut self, items: &[T]) -> Option<T> {
        (!items.is_empty()).then(|| items[self.below(items.len())].clone())
    }
}

/// Runs `sequence` for every seed, printing the whole log of the one that
/// fails.
fn for_seeds(seeds: u64, sequence: impl Fn(u64, &mut Vec<String>)) {
    for seed in 1..=seeds {
        let mut log = Vec::new();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sequence(seed, &mut log)));
        if let Err(panic) = outcome {
            let message = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            panic!("seed {seed}: {message}\nthe whole sequence:\n  {}", log.join("\n  "));
        }
    }
}

// ── A line: stale tries ─────────────────────────────────────────────────

const T0: SystemTime = SystemTime::UNIX_EPOCH;

fn policy(rng: &mut Rng) -> Policy {
    Policy {
        local: rng.chance(3),
        can_start: rng.chance(2),
        install_on: rng.chance(3).then(|| "Linux x86_64".to_string()),
        quick: Duration::from_secs(5),
        after_loss: if rng.chance(2) { Duration::ZERO } else { Duration::from_secs(1) },
        grace: Duration::from_secs(30),
        list_wait: rng.chance(2).then(|| Duration::from_secs(10)),
    }
}

fn failure(rng: &mut Rng) -> Failure {
    match rng.below(4) {
        0 => Failure::Unreachable("no route".into()),
        1 => Failure::NoAnswer,
        2 => Failure::Closed,
        _ => Failure::NotLetIn("Permission denied (publickey).".into()),
    }
}

/// A try other than `current`: one that is over, or a number no try has
/// had yet.
fn stale(rng: &mut Rng, current: Attempt) -> Attempt {
    if current > 0 && rng.chance(3) {
        current + 1 + rng.below(3) as Attempt
    } else if current == 0 {
        1 + rng.below(3) as Attempt
    } else {
        rng.below(current as usize) as Attempt
    }
}

/// An event of every line about try `attempt`, or one that names none.
fn line_event(rng: &mut Rng, attempt: Attempt) -> line::Event {
    let at = T0 + Duration::from_secs(rng.below(1000) as u64);
    match rng.below(10) {
        0 => line::Event::Reached(attempt),
        1 => line::Event::Failed(attempt, failure(rng), at),
        2 => line::Event::Closed { attempt, intended: rng.chance(3), at },
        3 => line::Event::Synced(attempt, if rng.chance(4) { Err(None) } else { Ok(()) }, at),
        4 => line::Event::Fired(Timer::Retry(attempt), at),
        5 => line::Event::Fired(Timer::List(attempt), at),
        6 => line::Event::TryNow { replace: rng.chance(4) },
        7 => line::Event::Restart,
        _ => line::Event::Reached(attempt),
    }
}

/// Whether `event` speaks of a try, and so is stale when that try is not
/// the line's latest.
fn names_a_try(event: &line::Event) -> bool {
    !matches!(event, line::Event::Start | line::Event::TryNow { .. } | line::Event::Restart | line::Event::Leaving)
}

fn phone_sequence(seed: u64, log: &mut Vec<String>) {
    use line::phone::{Event, Line};
    let mut rng = Rng::seeded(seed);
    let mut line = Line::new(policy(&mut rng));
    line.apply(line::Event::Start);
    for _ in 0..200 {
        let current = line.attempt();
        let make_stale = rng.chance(2);
        let attempt = if make_stale { stale(&mut rng, current) } else { current };
        let event = match rng.below(8) {
            0 => Event::Backgrounded,
            1 => Event::Foreground,
            2 => Event::NetworkChanged,
            3 => Event::Pinged(attempt, rng.chance(2)),
            _ => Event::Line(line_event(&mut rng, attempt)),
        };
        let stale_news = make_stale
            && match &event {
                Event::Line(event) => names_a_try(event),
                Event::Pinged(..) => true,
                _ => false,
            };
        let before = format!("{line:?}");
        log.push(format!("{event:?}{}", if stale_news { " (stale)" } else { "" }));
        let effects = line.apply(event);
        log.last_mut().expect("just pushed").push_str(&format!(" → {effects:?}"));
        if stale_news {
            assert!(effects.is_empty(), "news of a try that is over asked for {effects:?}");
            assert_eq!(format!("{line:?}"), before, "news of a try that is over changed the line");
        }
    }
}

fn window_sequence(seed: u64, log: &mut Vec<String>) {
    use line::window::{Event, Line, Seat};
    let mut rng = Rng::seeded(seed);
    let mut line = Line::new(policy(&mut rng), rng.chance(4));
    line.apply(line::Event::Start);
    for _ in 0..200 {
        let current = line.attempt();
        let make_stale = rng.chance(2);
        let attempt = if make_stale { stale(&mut rng, current) } else { current };
        let event = match rng.below(8) {
            0 => Event::Seat(attempt, if rng.chance(2) { Seat::Taken } else { Seat::HeldElsewhere { restored: true } }),
            1 => Event::Refused(
                attempt,
                Refusal::OtherBuild { daemon: "old".into(), this: "new".into(), sessions: Some(1) },
            ),
            2 => Event::Question,
            3 => Event::Answered { no: rng.chance(3) },
            _ => Event::Line(line_event(&mut rng, attempt)),
        };
        let stale_news = make_stale
            && match &event {
                Event::Line(event) => names_a_try(event),
                Event::Seat(..) | Event::Refused(..) => true,
                _ => false,
            };
        let before = format!("{line:?}");
        log.push(format!("{event:?}{}", if stale_news { " (stale)" } else { "" }));
        let effects = line.apply(event);
        log.last_mut().expect("just pushed").push_str(&format!(" → {effects:?}"));
        if stale_news {
            assert!(effects.is_empty(), "news of a try that is over asked for {effects:?}");
            assert_eq!(format!("{line:?}"), before, "news of a try that is over changed the line");
        }
    }
}

#[test]
fn news_of_a_try_that_is_over_changes_nothing_on_the_phone() {
    for_seeds(300, phone_sequence);
}

#[test]
fn news_of_a_try_that_is_over_changes_nothing_in_the_window() {
    for_seeds(300, window_sequence);
}

// ── The person's order ──────────────────────────────────────────────────

/// `sorted` restricted to the keys in `of`, in its own order.
fn among(sorted: &[u32], of: &BTreeSet<u32>) -> Vec<u32> {
    sorted.iter().copied().filter(|k| of.contains(k)).collect()
}

fn order_sequence(seed: u64, log: &mut Vec<String>) {
    let mut rng = Rng::seeded(seed);
    let mut order: Order<u32> = Order::default();
    // Every session in the order it came in, with its pin; `here` are the
    // ones listed now — a computer away takes its sessions out a while.
    let mut came: Vec<(u32, bool)> = Vec::new();
    let mut here: BTreeSet<u32> = BTreeSet::new();
    let mut next = 0u32;
    for _ in 0..200 {
        let listed = |came: &[(u32, bool)], here: &BTreeSet<u32>| -> Vec<(u32, bool)> {
            came.iter().copied().filter(|(k, _)| here.contains(k)).collect()
        };
        let before = order.arrange(listed(&came, &here));
        match rng.below(6) {
            0 => {
                next += 1;
                came.push((next, rng.chance(4)));
                here.insert(next);
                log.push(format!("came {next}"));
            }
            1 => {
                // Away or back: the rest keep their places among themselves.
                let key = rng.pick(&came).map(|(k, _)| k);
                let Some(key) = key else { continue };
                let away = here.remove(&key);
                if !away {
                    here.insert(key);
                }
                log.push(format!("{} {key}", if away { "away" } else { "back" }));
                let after = order.arrange(listed(&came, &here));
                let both: BTreeSet<u32> = here.iter().copied().filter(|k| *k != key).collect();
                assert_eq!(among(&after, &both), among(&before, &both), "a row moved because another came or went");
            }
            2..=4 => {
                // Dropped at `index` of the list as shown without it, within
                // its own section: the pin decides the section, not the drop.
                let Some(key) = rng.pick(&before) else { continue };
                let pinned = came.iter().find(|(k, _)| *k == key).expect("listed").1;
                let without: Vec<u32> = before.iter().copied().filter(|k| *k != key).collect();
                let line = without.iter().filter(|k| came.iter().any(|(c, p)| c == *k && *p)).count();
                let index = if pinned { rng.below(line + 1) } else { line + rng.below(without.len() - line + 1) };
                log.push(format!("place {key} at {index} of {without:?}"));
                order.place(&before, key, index);
                let mut expected = without.clone();
                expected.insert(index, key);
                let after = order.arrange(listed(&came, &here));
                assert_eq!(after, expected, "the row is not where it was put, or the rest moved");
            }
            _ => {
                let Some(key) = rng.pick(&before) else { continue };
                let entry = came.iter_mut().find(|(k, _)| *k == key).expect("listed");
                entry.1 = !entry.1;
                let pinned = entry.1;
                log.push(format!("{} {key}", if pinned { "pin" } else { "unpin" }));
                order.pin(listed(&came, &here), key);
                let after = order.arrange(listed(&came, &here));
                // It stands on the line between the sections; the rest keep
                // their order.
                let line = after.iter().filter(|k| came.iter().any(|(c, p)| c == *k && *p)).count();
                let at = after.iter().position(|k| *k == key).expect("still listed");
                assert_eq!(at, if pinned { line - 1 } else { line }, "{after:?}");
                let rest: BTreeSet<u32> = here.iter().copied().filter(|k| *k != key).collect();
                assert_eq!(among(&after, &rest), among(&before, &rest), "a pin moved another row");
            }
        }
        // Whatever happened: every listed row once, the pinned first.
        let after = order.arrange(listed(&came, &here));
        assert_eq!(after.iter().copied().collect::<BTreeSet<_>>(), here, "a row lost or doubled");
        let pins: Vec<bool> = after.iter().map(|k| came.iter().any(|(c, p)| c == k && *p)).collect();
        assert!(pins.windows(2).all(|w| w[0] >= w[1]), "a pinned row below an unpinned one: {after:?}");
    }
}

#[test]
fn the_order_holds_whatever_comes_and_goes() {
    for_seeds(400, order_sequence);
}

// ── `computers`: the window's own writes ────────────────────────────────

const HOSTS: [&str; 5] = ["desk", "laptop", "nas", "pi", "build"];

/// What the window has lines to, as its effects said: host and whether it is
/// on trial.
#[derive(Default, Debug)]
struct Lines(BTreeMap<Computer, (String, bool)>);

impl Lines {
    fn apply(&mut self, effects: &[computers::Effect]) {
        for effect in effects {
            match effect {
                computers::Effect::Add { computer, host, trial } => {
                    let old = self.0.insert(*computer, (host.clone(), *trial));
                    assert!(old.is_none(), "computer {computer} added twice");
                }
                computers::Effect::Drop(computer) => {
                    assert!(self.0.remove(computer).is_some(), "computer {computer} dropped without a line");
                }
                computers::Effect::Adopted { computer, .. } => {
                    self.0.get_mut(computer).expect("adopted a line").1 = false;
                }
                computers::Effect::WriteComputers(_) | computers::Effect::WriteVoiceHost(_) => {}
            }
        }
    }

    /// Whether these lines follow a file that names `wanted`: a line to
    /// every host it names — one being tried stays on trial until it is
    /// adopted or given up — and no kept line to one it does not.
    fn follow(&self, wanted: &BTreeSet<String>) -> bool {
        let all: BTreeSet<&String> = self.0.values().map(|(host, _)| host).collect();
        let kept = self.0.values().filter(|(_, trial)| !trial).map(|(host, _)| host);
        wanted.iter().all(|host| all.contains(host)) && kept.into_iter().all(|host| wanted.contains(host))
    }
}

fn reading(computers: &[String]) -> computers::Event {
    computers::Event::Configured { computers: computers.to_vec(), voice_host: None }
}

fn wanted(list: &[String]) -> BTreeSet<String> {
    list.iter().map(|h| h.trim().to_string()).filter(|h| !h.is_empty()).collect()
}

/// A list of hosts the person might have written, blanks and doubles too.
fn some_list(rng: &mut Rng) -> Vec<String> {
    (0..rng.below(5))
        .map(|_| match rng.below(8) {
            0 => "  ".to_string(),
            1 => format!(" {} ", HOSTS[rng.below(HOSTS.len())]),
            _ => HOSTS[rng.below(HOSTS.len())].to_string(),
        })
        .collect()
}

/// The hosts a write should name: the file as last read, with the window's
/// changes not read back yet laid over it.
fn meant(file: &[String], adopted: &BTreeSet<String>, removed: &BTreeSet<String>) -> BTreeSet<String> {
    wanted(file).union(adopted).filter(|h| !removed.contains(*h)).cloned().collect()
}

fn computers_sequence(seed: u64, log: &mut Vec<String>) {
    let mut rng = Rng::seeded(seed);
    let mut window = Computers::new(1);
    let mut lines = Lines::default();
    // Every list the window wrote, oldest first: the file passes through
    // each of them.
    let mut written: Vec<Vec<String>> = Vec::new();
    let step = |window: &mut Computers,
                lines: &mut Lines,
                written: &mut Vec<Vec<String>>,
                event: computers::Event,
                log: &mut Vec<String>| {
        log.push(format!("{event:?}"));
        let effects = window.apply(event);
        log.last_mut().expect("just pushed").push_str(&format!(" → {effects:?}"));
        lines.apply(&effects);
        for effect in effects {
            if let computers::Effect::WriteComputers(list) = effect {
                written.push(list);
            }
        }
    };
    for _ in 0..100 {
        let ours: Vec<Computer> = lines.0.keys().copied().collect();
        let event = match rng.below(7) {
            // A reading: the file as the person left it, or as a write left it.
            0 => reading(&some_list(&mut rng)),
            1 => match rng.pick(&written) {
                Some(list) => reading(&list),
                None => continue,
            },
            2 => computers::Event::Try(HOSTS[rng.below(HOSTS.len())].to_string()),
            3 => match rng.pick(&ours) {
                Some(computer) => computers::Event::Adopt {
                    computer,
                    replacing: rng.chance(3).then(|| rng.pick(&ours)).flatten(),
                    name: rng.chance(2).then(|| "Desk".to_string()),
                },
                None => continue,
            },
            4 => match rng.pick(&ours) {
                Some(computer) => computers::Event::GiveUp(computer),
                None => continue,
            },
            5 => match rng.pick(&ours) {
                Some(computer) => computers::Event::Remove(computer),
                None => continue,
            },
            _ => computers::Event::WriteFailed,
        };
        step(&mut window, &mut lines, &mut written, event, log);
    }

    // A failed write gives every expectation up: the next reading is
    // followed exactly, whatever was expected before.
    let file = some_list(&mut rng);
    step(&mut window, &mut lines, &mut written, computers::Event::WriteFailed, log);
    step(&mut window, &mut lines, &mut written, reading(&file), log);
    assert!(lines.follow(&wanted(&file)), "after a failed write the file is not followed: {lines:?}");

    // Several changes before any is read back, and perhaps the person's own
    // save among them: every write holds the file as last read with every
    // change of the window's laid over it — those adopted in, those removed
    // out. Then every write read back, in the order written: nothing is
    // expected any more, and a reading after them is followed exactly.
    let pending = written.len();
    let mut file = file;
    let mut adopted: BTreeSet<String> = BTreeSet::new();
    let mut removed: BTreeSet<String> = BTreeSet::new();
    for _ in 0..rng.below(6) {
        let ours: Vec<Computer> = lines.0.keys().copied().collect();
        let event = match (rng.below(4), rng.pick(&ours)) {
            (0, Some(computer)) => {
                // Out of the list only if it was in it: one being tried
                // that the file does not name has nothing to remove.
                if let Some((host, _)) = lines.0.get(&computer)
                    && meant(&file, &adopted, &removed).contains(host)
                {
                    adopted.remove(host);
                    removed.insert(host.clone());
                }
                computers::Event::Remove(computer)
            }
            (1, _) => computers::Event::Try(HOSTS[rng.below(HOSTS.len())].to_string()),
            (2, _) => {
                // A reading that shows a change of the window's ends it:
                // the person may take back out what was adopted, or put
                // back what was removed.
                file = some_list(&mut rng);
                let now = wanted(&file);
                adopted.retain(|h| !now.contains(h));
                removed.retain(|h| now.contains(h));
                reading(&file)
            }
            (_, Some(computer)) => {
                if let Some((host, true)) = lines.0.get(&computer) {
                    removed.remove(host);
                    adopted.insert(host.clone());
                }
                computers::Event::Adopt { computer, replacing: None, name: None }
            }
            (_, None) => continue,
        };
        let before = written.len();
        step(&mut window, &mut lines, &mut written, event, log);
        if written.len() > before {
            let last = wanted(&written[written.len() - 1]);
            assert_eq!(last, meant(&file, &adopted, &removed), "a write lost a change made before it");
        }
    }
    let since: Vec<Vec<String>> = written[pending..].to_vec();
    for list in since {
        step(&mut window, &mut lines, &mut written, reading(&list), log);
    }
    let file = some_list(&mut rng);
    step(&mut window, &mut lines, &mut written, reading(&file), log);
    assert!(lines.follow(&wanted(&file)), "a write read back is still expected: {lines:?}");
}

#[test]
fn the_windows_own_writes_are_expected_only_until_read_back() {
    for_seeds(400, computers_sequence);
}

// ── The list: no move without its computer's rows ───────────────────────

fn row(id: u64, pinned: bool) -> SessionInfo {
    SessionInfo {
        id: SessionId(id),
        incarnation: 1,
        name: format!("s{id}"),
        user_name: None,
        cwd: WirePath::new("/"),
        title: String::new(),
        cols: 80,
        rows: 24,
        lifecycle: Lifecycle::Running,
        agent: None,
        pinned,
    }
}

fn list_sequence(seed: u64, log: &mut Vec<String>) {
    type K = molf_layout::SessionId;
    let mut rng = Rng::seeded(seed);
    let computers: [u16; 2] = [0, 4];
    let mut list: Sessions<K> = Sessions::default();
    for _ in 0..200 {
        let computer = rng.pick(&computers).expect("two");
        let id = 1 + rng.below(5) as u64;
        let shown = list.arranged().to_vec();
        let among = rng.chance(2).then_some(computer);
        let event = match rng.below(9) {
            0 => {
                sessions::Event::Listed(computer, (1..=rng.below(5) as u64).map(|id| row(id, rng.chance(3))).collect())
            }
            1 => sessions::Event::Update(computer, Update::SessionAdded { session: row(id, rng.chance(3)) }),
            2 => sessions::Event::Update(computer, Update::SessionChanged { session: row(id, rng.chance(3)) }),
            3 => sessions::Event::Update(computer, Update::SessionRemoved { session: SessionId(id) }),
            4 => sessions::Event::Online(computer, !rng.chance(4)),
            5 => sessions::Event::Dropped(computer),
            6 => sessions::Event::Pin(K::new(computer, id), rng.chance(2)),
            7 => sessions::Event::Place {
                key: K::new(computer, id),
                index: rng.below(shown.len() + 1),
                pinned: rng.chance(2),
                among,
            },
            _ => sessions::Event::Move {
                key: K::new(computer, id),
                to: rng.below(shown.len() + 1),
                pinned: rng.chance(2),
                among,
            },
        };
        log.push(format!("{event:?}"));
        let effects = list.apply(event);
        log.last_mut().expect("just pushed").push_str(&format!(" → {effects:?}"));
        let after = list.arranged().to_vec();
        // Every computer one of whose rows changed place among its own.
        for computer in &computers {
            let of = |keys: &[K]| keys.iter().filter(|k| k.computer == *computer).copied().collect::<Vec<K>>();
            if of(&shown) != of(&after) {
                assert!(
                    effects.contains(&sessions::Effect::Rows(*computer)),
                    "{computer}'s rows moved without its Rows: {effects:?}"
                );
            }
        }
    }
}

#[test]
fn a_row_moves_only_with_its_computers_rows() {
    for_seeds(300, list_sequence);
}
