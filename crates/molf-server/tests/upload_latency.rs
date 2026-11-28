//! What a file on its way to the daemon does to everything else on the same
//! connection, over a link that carries only so much: how long a keystroke
//! takes to come back as a screen, how long a screen somebody else caused
//! takes, and how fast the file itself goes.
//!
//! The link is a relay between the client and the daemon's socket
//! ([`Link`]): so many bytes a second each way, a delay, and a buffer in
//! front that takes bytes before the link has carried them — `ssh` takes
//! about two megabytes that way (its channel window), a phone's TCP far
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
    collections::VecDeque,
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use common::*;
use molf_client::ScreenReplica;
use molf_proto::*;

/// A link between a client and the daemon.
#[derive(Clone, Copy)]
struct Link {
    name: &'static str,
    /// Bytes a second, each way.
    rate: usize,
    /// One way.
    delay: Duration,
    /// What is taken from the sender before the link has carried it.
    swallowed: usize,
}

const SSH: usize = 2 * 1024 * 1024;
const PHONE: usize = 16 * 1024;

const fn mbit(n: usize) -> usize {
    n * 1_000_000 / 8
}

/// Bytes waiting for the link, at most `room` of them.
struct Waiting {
    bytes: Mutex<(VecDeque<u8>, bool)>,
    moved: Condvar,
    room: usize,
}

/// One direction of the link: three threads, so that a reader that takes
/// bytes early, a link that carries them slowly and a far end that gets
/// them late are three different things, as they are over a network.
fn carry(mut from: UnixStream, mut to: UnixStream, link: Link) {
    let waiting = Arc::new(Waiting { bytes: Default::default(), moved: Condvar::new(), room: link.swallowed });
    let taking = waiting.clone();
    std::thread::spawn(move || {
        let mut buffer = vec![0; 16 * 1024];
        loop {
            let read = from.read(&mut buffer).unwrap_or(0);
            let mut held = taking.bytes.lock().unwrap();
            if read == 0 {
                held.1 = true;
                taking.moved.notify_all();
                return;
            }
            let mut rest = &buffer[..read];
            while !rest.is_empty() {
                while held.0.len() >= taking.room {
                    held = taking.moved.wait(held).unwrap();
                }
                let fits = (taking.room - held.0.len()).min(rest.len());
                held.0.extend(&rest[..fits]);
                rest = &rest[fits..];
                taking.moved.notify_all();
            }
        }
    });
    let (late, arriving) = std::sync::mpsc::channel::<(Instant, Vec<u8>)>();
    std::thread::spawn(move || {
        // Five milliseconds of the link at a time: fine enough that a
        // keystroke is not held for a slice, coarse enough to sleep on.
        let slice = (link.rate / 200).max(64);
        let mut free = Instant::now();
        loop {
            let mut held = waiting.bytes.lock().unwrap();
            while held.0.is_empty() {
                if held.1 {
                    return;
                }
                held = waiting.moved.wait(held).unwrap();
            }
            let take = slice.min(held.0.len());
            let bytes: Vec<u8> = held.0.drain(..take).collect();
            waiting.moved.notify_all();
            drop(held);
            free = free.max(Instant::now()) + Duration::from_secs_f64(bytes.len() as f64 / link.rate as f64);
            std::thread::sleep(free.saturating_duration_since(Instant::now()));
            if late.send((free + link.delay, bytes)).is_err() {
                return;
            }
        }
    });
    std::thread::spawn(move || {
        for (at, bytes) in arriving {
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            if to.write_all(&bytes).is_err() {
                return;
            }
        }
        let _ = to.shutdown(std::net::Shutdown::Write);
    });
}

/// A client whose every byte to the daemon and back goes over `link`.
fn connect_over(daemon: &Daemon, link: Link) -> Peer {
    let (ours, theirs) = UnixStream::pair().expect("a socket pair");
    let far = UnixStream::connect(daemon.dirs.socket()).expect("the daemon's socket");
    carry(theirs.try_clone().unwrap(), far.try_clone().unwrap(), link);
    carry(far, theirs, link);
    peer(
        molf_client::over(ours, Encoding::MessagePack, ClientHello::new("test-afar", Role::WindowAfar))
            .expect("connect"),
    )
}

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
