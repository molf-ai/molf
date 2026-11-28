//! What a file on its way to the daemon does to everything else on the same
//! connection, over a link that carries only so much: how long a keystroke
//! takes to come back as a screen, how long a screen somebody else caused
//! takes, and how fast the file itself goes.
//!
//! The link is a relay between the client and the daemon's socket
//! (`common::Link`): so many bytes a second each way, a delay, and a buffer
//! in front that takes bytes before the link has carried them — `ssh`
//! takes two megabytes that way (its channel window), a phone's TCP far
//! less.
//!
//! One check (D359): with a file on its way, a keystroke still comes back
//! within a second on a link where the file alone would hold it for four.
//! The table is a measurement, run by hand to compare builds:
//!
//! ```text
//! cargo test --release -p molf-server --test upload_latency -- --ignored --nocapture
//! ```
#![cfg(unix)]

mod common;

use std::{
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use common::{link::*, *};
use molf_client::ScreenReplica;
use molf_proto::*;

/// A file that is never read off a disk and never ends by itself.
struct Zeros;

impl Read for Zeros {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        buffer.fill(0);
        Ok(buffer.len())
    }
}

/// A file going to the daemon until dropped.
struct Sending {
    stop: Arc<AtomicBool>,
    taken: Arc<AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn send_a_file(peer: &Peer, size: u64) -> Sending {
    let (stop, taken) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
    let (client, stopped, heard) = (peer.client.clone(), stop.clone(), taken.clone());
    let thread = std::thread::spawn(move || {
        let _ = futures::executor::block_on(molf_client::upload::send(
            |call| client.request(call),
            "big.bin",
            size,
            &mut Zeros,
            |taken| heard.store(taken, Ordering::Release),
            || stopped.load(Ordering::Acquire),
        ));
    });
    Sending { stop, taken, thread: Some(thread) }
}

impl Drop for Sending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// How long `typist` typing a word takes to show on `watcher`'s screen.
/// `None` when it did not within `patience`.
fn echo(
    typist: &Peer,
    watcher: &Peer,
    session: &SessionInfo,
    replica: &mut ScreenReplica,
    word: &str,
    patience: Duration,
) -> Option<Duration> {
    let typed = Instant::now();
    typist.client.input(session.id, session.incarnation, InputEvent::Text { text: word.to_string() });
    while typed.elapsed() < patience {
        // A screen's rows come without the blanks at their end.
        if text_of(replica).contains(word.trim_end()) {
            return Some(typed.elapsed());
        }
        match watcher.events.recv_timeout(Duration::from_millis(20)) {
            Ok(molf_client::Event::Update(update)) => {
                if let Update::Screen { delta } = *update
                    && delta.session == session.id
                    && replica.apply(&delta).is_err()
                {
                    *replica = watcher.attach(session.id);
                }
            }
            Ok(molf_client::Event::Closed { .. }) => return None,
            Err(_) => {}
        }
    }
    None
}

#[derive(Default)]
struct Times(Vec<Option<Duration>>);

impl Times {
    fn median_and_worst(&self, patience: Duration) -> String {
        let mut times: Vec<Duration> = self.0.iter().map(|time| time.unwrap_or(patience)).collect();
        if times.is_empty() {
            return "-".into();
        }
        times.sort();
        let lost = self.0.iter().filter(|time| time.is_none()).count();
        let mark = if lost > 0 { format!(" ({lost} never)") } else { String::new() };
        format!("{:>5} / {:>5} ms{mark}", times[times.len() / 2].as_millis(), times[times.len() - 1].as_millis())
    }

    fn worst(&self, patience: Duration) -> Duration {
        self.0.iter().map(|time| time.unwrap_or(patience)).max().unwrap_or_default()
    }
}

struct Measured {
    /// Typed by the client behind the link, seen by it.
    typed: Times,
    /// Typed by a client beside the daemon, seen behind the link: the way
    /// back alone.
    watched: Times,
    /// Bytes of the file the daemon took, a second.
    carried: f64,
}

/// `rounds` words typed over the link and as many beside the daemon, one
/// every `pace`, with a file on its way or without.
fn measure(link: Link, sending: bool, rounds: usize, patience: Duration) -> Measured {
    let daemon = start();
    let near = connect(&daemon);
    let afar = connect_over(&daemon, link);
    // `cat` on a terminal: what is typed comes back from the terminal
    // itself, at once.
    let session = near.spawn_program(&common::tmp(), Some(common::sh()), &["-c", "cat"]);
    let mut replica = afar.attach(session.id);
    assert!(echo(&afar, &afar, &session, &mut replica, "ready ", WAIT).is_some(), "the session echoes");

    let file = sending.then(|| send_a_file(&afar, 1 << 40));
    let began = Instant::now();
    if sending {
        // The file is on the wire before the first word.
        std::thread::sleep(Duration::from_millis(500));
    }
    let (mut typed, mut watched) = (Times::default(), Times::default());
    for round in 0..rounds {
        typed.0.push(echo(&afar, &afar, &session, &mut replica, &format!("t{round:03} "), patience));
        std::thread::sleep(Duration::from_millis(100));
        watched.0.push(echo(&near, &afar, &session, &mut replica, &format!("w{round:03} "), patience));
        std::thread::sleep(Duration::from_millis(100));
    }
    let carried =
        file.as_ref().map_or(0.0, |file| file.taken.load(Ordering::Acquire) as f64 / began.elapsed().as_secs_f64());
    drop(file);
    Measured { typed, watched, carried }
}

#[test]
#[ignore = "a measurement, not a check"]
fn typing_while_a_file_is_sent() {
    let patience = Duration::from_secs(30);
    let delay = Duration::from_millis(20);
    let links = [
        Link { name: "phone   1 Mbit/s", rate: mbit(1), delay, swallowed: PHONE },
        Link { name: "ssh     1 Mbit/s", rate: mbit(1), delay, swallowed: SSH },
        Link { name: "phone  10 Mbit/s", rate: mbit(10), delay, swallowed: PHONE },
        Link { name: "ssh    10 Mbit/s", rate: mbit(10), delay, swallowed: SSH },
        Link { name: "ssh   100 Mbit/s", rate: mbit(100), delay, swallowed: SSH },
        Link { name: "ssh 10 Mbit/s far", rate: mbit(10), delay: Duration::from_millis(100), swallowed: SSH },
    ];
    println!("median / worst; typed = typed and seen over the link, watched = typed beside the daemon");
    println!("{:<18} {:<8} {:<22} {:<22} file, of the link", "link", "file", "typed", "watched");
    for link in links {
        for sending in [false, true] {
            let rounds = if sending { 8 } else { 5 };
            let measured = measure(link, sending, rounds, patience);
            println!(
                "{:<18} {:<8} {:<22} {:<22} {}",
                link.name,
                if sending { "sending" } else { "none" },
                measured.typed.median_and_worst(patience),
                measured.watched.median_and_worst(patience),
                if sending { format!("{:.0}%", 100.0 * measured.carried / link.rate as f64) } else { "-".into() },
            );
        }
    }
}

/// D359: the pieces of a file wait behind what a person typed, and only as
/// many are unanswered as the link carries in a moment — through `ssh`
/// too, which would take megabytes off the sender's hands. Before, a
/// megabyte was always on its way: four seconds of this link.
#[test]
fn a_keystroke_is_not_held_up_by_a_file() {
    let patience = Duration::from_secs(10);
    let link = Link { name: "", rate: mbit(2), delay: Duration::from_millis(20), swallowed: SSH };
    let measured = measure(link, true, 4, patience);
    let (typed, watched) = (measured.typed.worst(patience), measured.watched.worst(patience));
    assert!(typed < Duration::from_secs(1), "typed over the link: {typed:?}");
    assert!(watched < Duration::from_secs(1), "typed beside the daemon: {watched:?}");
    // Counted as its progress is heard — a quarter of a megabyte at a
    // time, of the megabyte these seconds carry — so the bound is loose.
    assert!(measured.carried > link.rate as f64 * 0.3, "the file keeps going: {} B/s", measured.carried);
}

/// A program that changes its title and rings its bell as fast as it can
/// says more than a slow link carries. Its titles are merged while the
/// socket is full — the latest wins — so the screens of other sessions
/// still come; queued one by one, they kept every screen behind a line
/// that only grew, until the connection was ended for it.
#[test]
fn a_flood_of_titles_does_not_hold_up_screens() {
    let patience = Duration::from_secs(10);
    let link = Link { name: "", rate: mbit(1), delay: Duration::from_millis(20), swallowed: SSH };
    let daemon = start();
    let near = connect(&daemon);
    let afar = connect_over(&daemon, link);
    assert!(matches!(afar.call(Call::Subscribe), CallResult::State(_)), "told of every session");
    let spew = "i=0; while :; do i=$((i+1)); printf '\\033]0;title %s\\007\\007' $i; done";
    let loud = near.spawn_program(&common::tmp(), Some(common::sh()), &["-c", spew]);
    let session = near.spawn_program(&common::tmp(), Some(common::sh()), &["-c", "cat"]);
    let mut replica = afar.attach(session.id);
    assert!(echo(&afar, &afar, &session, &mut replica, "ready ", WAIT).is_some(), "the session echoes");
    // The flood has had its seconds to pile up.
    std::thread::sleep(Duration::from_secs(2));
    let mut times = Times::default();
    for round in 0..4 {
        times.0.push(echo(&afar, &afar, &session, &mut replica, &format!("t{round:03} "), patience));
        std::thread::sleep(Duration::from_millis(200));
    }
    let worst = times.worst(patience);
    assert!(worst < Duration::from_secs(2), "typed while titles flood: {worst:?}");
    assert!(afar.client.is_connected());
    // And the titles still come: the latest, not all of them.
    let titled = afar.wait_for(|update| match update {
        Update::Meta(meta) if meta.session == loud.id => meta.title.clone(),
        _ => None,
    });
    assert!(titled.is_some_and(|title| title.starts_with("title ")));
}
