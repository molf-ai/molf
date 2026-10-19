//! The core's automata under random sequences of events, as the layout is
//! in `molf-layout/tests/model.rs`: what the scenarios in each module's own
//! tests promise one case at a time, held over every sequence a seed makes.
//!
//! - a link: news of a try that is over changes nothing and asks for
//!   nothing, whatever state the link is in;
//! - the person's order: a row keeps its place among the others whatever
//!   comes and goes, and lands where it was put;
//! - `hosts`: the window's own writes are expected only until a reading
//!   shows them, or a write fails — after that the file is followed exactly;
//!   and a change made before the earlier ones are read back is laid over
//!   them and over the file as last read, so a write holds them all and
//!   the person's own save too;
//! - the list: a row changes place only with `Rows` of its host, so a
//!   client that redraws a host on `Rows` (the phone) misses no move.
//!
//! A failing seed prints its whole sequence; the generator is the layout's,
//! so a seed reproduces without a crate.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, SystemTime},
};

use molf_core::{
    hosts::{self, HostId, Hosts},
    link::{self, Attempt, Failure, Policy, Refusal, Timer},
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

// ── A link: stale tries ─────────────────────────────────────────────────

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

/// An event of every link about try `attempt`, or one that names none.
fn link_event(rng: &mut Rng, attempt: Attempt) -> link::Event {
    let at = T0 + Duration::from_secs(rng.below(1000) as u64);
    match rng.below(10) {
        0 => link::Event::Reached(attempt),
        1 => link::Event::Failed(attempt, failure(rng), at),
        2 => link::Event::Closed { attempt, intended: rng.chance(3), at },
        3 => link::Event::Synced(attempt, if rng.chance(4) { Err(None) } else { Ok(()) }, at),
        4 => link::Event::Fired(Timer::Retry(attempt), at),
        5 => link::Event::Fired(Timer::List(attempt), at),
        6 => link::Event::TryNow { replace: rng.chance(4) },
        7 => link::Event::Restart,
        _ => link::Event::Reached(attempt),
    }
}

/// Whether `event` speaks of a try, and so is stale when that try is not
/// the link's latest.
fn names_a_try(event: &link::Event) -> bool {
    !matches!(event, link::Event::Start | link::Event::TryNow { .. } | link::Event::Restart | link::Event::Leaving)
}

fn phone_sequence(seed: u64, log: &mut Vec<String>) {
    use link::phone::{Event, Link};
    let mut rng = Rng::seeded(seed);
    let mut link = Link::new(policy(&mut rng));
    link.apply(link::Event::Start);
    for _ in 0..200 {
        let current = link.attempt();
        let make_stale = rng.chance(2);
        let attempt = if make_stale { stale(&mut rng, current) } else { current };
        let event = match rng.below(8) {
            0 => Event::Backgrounded,
            1 => Event::Foreground,
            2 => Event::NetworkChanged,
            3 => Event::Pinged(attempt, rng.chance(2)),
            _ => Event::Link(link_event(&mut rng, attempt)),
        };
        let stale_news = make_stale
            && match &event {
                Event::Link(event) => names_a_try(event),
                Event::Pinged(..) => true,
                _ => false,
            };
        let before = format!("{link:?}");
        log.push(format!("{event:?}{}", if stale_news { " (stale)" } else { "" }));
        let effects = link.apply(event);
        log.last_mut().expect("just pushed").push_str(&format!(" → {effects:?}"));
        if stale_news {
            assert!(effects.is_empty(), "news of a try that is over asked for {effects:?}");
            assert_eq!(format!("{link:?}"), before, "news of a try that is over changed the link");
        }
    }
}

fn window_sequence(seed: u64, log: &mut Vec<String>) {
    use link::window::{Event, Link, Seat};
    let mut rng = Rng::seeded(seed);
    let mut link = Link::new(policy(&mut rng), rng.chance(4));
    link.apply(link::Event::Start);
    for _ in 0..200 {
        let current = link.attempt();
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
            _ => Event::Link(link_event(&mut rng, attempt)),
        };
        let stale_news = make_stale
            && match &event {
                Event::Link(event) => names_a_try(event),
                Event::Seat(..) | Event::Refused(..) => true,
                _ => false,
            };
        let before = format!("{link:?}");
        log.push(format!("{event:?}{}", if stale_news { " (stale)" } else { "" }));
        let effects = link.apply(event);
        log.last_mut().expect("just pushed").push_str(&format!(" → {effects:?}"));
        if stale_news {
            assert!(effects.is_empty(), "news of a try that is over asked for {effects:?}");
            assert_eq!(format!("{link:?}"), before, "news of a try that is over changed the link");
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
    // ones listed now — a host away takes its sessions out a while.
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
                let link = without.iter().filter(|k| came.iter().any(|(c, p)| c == *k && *p)).count();
                let index = if pinned { rng.below(link + 1) } else { link + rng.below(without.len() - link + 1) };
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
                let link = after.iter().filter(|k| came.iter().any(|(c, p)| c == *k && *p)).count();
                let at = after.iter().position(|k| *k == key).expect("still listed");
                assert_eq!(at, if pinned { link - 1 } else { link }, "{after:?}");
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

// ── `hosts`: the window's own writes ────────────────────────────────

const DESTINATIONS: [&str; 5] = ["desk", "laptop", "nas", "pi", "build"];

/// What the window has links to, as its effects said: destination and whether it is
/// on trial.
#[derive(Default, Debug)]
struct Links(BTreeMap<HostId, (String, bool)>);

impl Links {
    fn apply(&mut self, effects: &[hosts::Effect]) {
        for effect in effects {
            match effect {
                hosts::Effect::Add { host, destination, trial } => {
                    let old = self.0.insert(*host, (destination.clone(), *trial));
                    assert!(old.is_none(), "host {host} added twice");
                }
                hosts::Effect::Drop(host) => {
                    assert!(self.0.remove(host).is_some(), "host {host} dropped without a link");
                }
                hosts::Effect::Adopted { host, .. } => {
                    self.0.get_mut(host).expect("adopted a link").1 = false;
                }
                hosts::Effect::WriteHosts(_) | hosts::Effect::WriteVoiceHost(_) => {}
            }
        }
    }

    /// Whether these links follow a file that names `wanted`: a link to
    /// every destination it names — one being tried stays on trial until it is
    /// adopted or given up — and no kept link to one it does not.
    fn follow(&self, wanted: &BTreeSet<String>) -> bool {
        let all: BTreeSet<&String> = self.0.values().map(|(destination, _)| destination).collect();
        let kept = self.0.values().filter(|(_, trial)| !trial).map(|(destination, _)| destination);
        wanted.iter().all(|destination| all.contains(destination))
            && kept.into_iter().all(|destination| wanted.contains(destination))
    }
}

fn reading(hosts: &[String]) -> hosts::Event {
    hosts::Event::Configured { hosts: hosts.to_vec(), voice_host: None }
}

fn wanted(list: &[String]) -> BTreeSet<String> {
    list.iter().map(|h| h.trim().to_string()).filter(|h| !h.is_empty()).collect()
}

/// A list of destinations the person might have written, blanks and doubles too.
fn some_list(rng: &mut Rng) -> Vec<String> {
    (0..rng.below(5))
        .map(|_| match rng.below(8) {
            0 => "  ".to_string(),
            1 => format!(" {} ", DESTINATIONS[rng.below(DESTINATIONS.len())]),
            _ => DESTINATIONS[rng.below(DESTINATIONS.len())].to_string(),
        })
        .collect()
}

/// The destinations a write should name: the file as last read, with the window's
/// changes not read back yet laid over it.
fn meant(file: &[String], adopted: &BTreeSet<String>, removed: &BTreeSet<String>) -> BTreeSet<String> {
    wanted(file).union(adopted).filter(|h| !removed.contains(*h)).cloned().collect()
}

fn hosts_sequence(seed: u64, log: &mut Vec<String>) {
    let mut rng = Rng::seeded(seed);
    let mut window = Hosts::new(1);
    let mut links = Links::default();
    // Every list the window wrote, oldest first: the file passes through
    // each of them.
    let mut written: Vec<Vec<String>> = Vec::new();
    let step = |window: &mut Hosts,
                links: &mut Links,
                written: &mut Vec<Vec<String>>,
                event: hosts::Event,
                log: &mut Vec<String>| {
        log.push(format!("{event:?}"));
        let effects = window.apply(event);
        log.last_mut().expect("just pushed").push_str(&format!(" → {effects:?}"));
        links.apply(&effects);
        for effect in effects {
            if let hosts::Effect::WriteHosts(list) = effect {
                written.push(list);
            }
        }
    };
    for _ in 0..100 {
        let ours: Vec<HostId> = links.0.keys().copied().collect();
        let event = match rng.below(7) {
            // A reading: the file as the person left it, or as a write left it.
            0 => reading(&some_list(&mut rng)),
            1 => match rng.pick(&written) {
                Some(list) => reading(&list),
                None => continue,
            },
            2 => hosts::Event::Try(DESTINATIONS[rng.below(DESTINATIONS.len())].to_string()),
            3 => match rng.pick(&ours) {
                Some(host) => hosts::Event::Adopt {
                    host,
                    replacing: rng.chance(3).then(|| rng.pick(&ours)).flatten(),
                    name: rng.chance(2).then(|| "Desk".to_string()),
                },
                None => continue,
            },
            4 => match rng.pick(&ours) {
                Some(host) => hosts::Event::GiveUp(host),
                None => continue,
            },
            5 => match rng.pick(&ours) {
                Some(host) => hosts::Event::Remove(host),
                None => continue,
            },
            _ => hosts::Event::WriteFailed,
        };
        step(&mut window, &mut links, &mut written, event, log);
    }

    // A failed write gives every expectation up: the next reading is
    // followed exactly, whatever was expected before.
    let file = some_list(&mut rng);
    step(&mut window, &mut links, &mut written, hosts::Event::WriteFailed, log);
    step(&mut window, &mut links, &mut written, reading(&file), log);
    assert!(links.follow(&wanted(&file)), "after a failed write the file is not followed: {links:?}");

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
        let ours: Vec<HostId> = links.0.keys().copied().collect();
        let event = match (rng.below(4), rng.pick(&ours)) {
            (0, Some(host)) => {
                // Out of the list only if it was in it: one being tried
                // that the file does not name has nothing to remove.
                if let Some((destination, _)) = links.0.get(&host)
                    && meant(&file, &adopted, &removed).contains(destination)
                {
                    adopted.remove(destination);
                    removed.insert(destination.clone());
                }
                hosts::Event::Remove(host)
            }
            (1, _) => hosts::Event::Try(DESTINATIONS[rng.below(DESTINATIONS.len())].to_string()),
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
            (_, Some(host)) => {
                if let Some((destination, true)) = links.0.get(&host) {
                    removed.remove(destination);
                    adopted.insert(destination.clone());
                }
                hosts::Event::Adopt { host, replacing: None, name: None }
            }
            (_, None) => continue,
        };
        let before = written.len();
        step(&mut window, &mut links, &mut written, event, log);
        if written.len() > before {
            let last = wanted(&written[written.len() - 1]);
            assert_eq!(last, meant(&file, &adopted, &removed), "a write lost a change made before it");
        }
    }
    let since: Vec<Vec<String>> = written[pending..].to_vec();
    for list in since {
        step(&mut window, &mut links, &mut written, reading(&list), log);
    }
    let file = some_list(&mut rng);
    step(&mut window, &mut links, &mut written, reading(&file), log);
    assert!(links.follow(&wanted(&file)), "a write read back is still expected: {links:?}");
}

#[test]
fn the_windows_own_writes_are_expected_only_until_read_back() {
    for_seeds(400, hosts_sequence);
}

// ── The list: no move without its host's rows ───────────────────────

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
        repo: None,
        ports: None,
        port_details: None,
        queued: Vec::new(),
        last_reply: None,
    }
}

fn list_sequence(seed: u64, log: &mut Vec<String>) {
    type K = molf_layout::SessionId;
    let mut rng = Rng::seeded(seed);
    let hosts: [u16; 2] = [0, 4];
    let mut list: Sessions<K> = Sessions::default();
    for _ in 0..200 {
        let host = rng.pick(&hosts).expect("two");
        let id = 1 + rng.below(5) as u64;
        let shown = list.arranged().to_vec();
        let among = rng.chance(2).then_some(host);
        let event = match rng.below(9) {
            0 => sessions::Event::Listed(host, (1..=rng.below(5) as u64).map(|id| row(id, rng.chance(3))).collect()),
            1 => sessions::Event::Update(host, Update::SessionAdded { session: row(id, rng.chance(3)) }),
            2 => sessions::Event::Update(host, Update::SessionChanged { session: row(id, rng.chance(3)) }),
            3 => sessions::Event::Update(host, Update::SessionRemoved { session: SessionId(id) }),
            4 => sessions::Event::Online(host, !rng.chance(4)),
            5 => sessions::Event::Dropped(host),
            6 => sessions::Event::Pin(K::new(host, id), rng.chance(2)),
            7 => sessions::Event::Place {
                key: K::new(host, id),
                index: rng.below(shown.len() + 1),
                pinned: rng.chance(2),
                among,
            },
            _ => sessions::Event::Move {
                key: K::new(host, id),
                to: rng.below(shown.len() + 1),
                pinned: rng.chance(2),
                among,
            },
        };
        log.push(format!("{event:?}"));
        let effects = list.apply(event);
        log.last_mut().expect("just pushed").push_str(&format!(" → {effects:?}"));
        let after = list.arranged().to_vec();
        // Every host one of whose rows changed place among its own.
        for host in &hosts {
            let of = |keys: &[K]| keys.iter().filter(|k| k.host == *host).copied().collect::<Vec<K>>();
            if of(&shown) != of(&after) {
                assert!(
                    effects.contains(&sessions::Effect::Rows(*host)),
                    "{host}'s rows moved without its Rows: {effects:?}"
                );
            }
        }
    }
}

#[test]
fn a_row_moves_only_with_its_hosts_rows() {
    for_seeds(300, list_sequence);
}
