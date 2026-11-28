//! A link between a client and the daemon that carries only so much: a
//! relay on the daemon's socket with so many bytes a second each way, a
//! delay, and a buffer in front that takes bytes before the link has
//! carried them — `ssh` takes two megabytes that way (its channel window),
//! a phone's TCP far less. And it can be cut, either way, without either
//! end hearing of it: what a network does when it goes.

use std::{
    collections::VecDeque,
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use molf_proto::*;

use super::{Daemon, Peer, peer};

#[derive(Clone, Copy)]
pub struct Link {
    pub name: &'static str,
    /// Bytes a second, each way.
    pub rate: usize,
    /// One way.
    pub delay: Duration,
    /// What is taken from the sender before the link has carried it.
    pub swallowed: usize,
}

pub const SSH: usize = 2 * 1024 * 1024;
pub const PHONE: usize = 16 * 1024;

pub const fn mbit(n: usize) -> usize {
    n * 1_000_000 / 8
}

/// A link nobody would notice: for a test that only wants to cut it.
pub const FAST: Link = Link { name: "fast", rate: mbit(1000), delay: Duration::ZERO, swallowed: PHONE };

/// The link, for whoever wants it gone: what is sent a cut way is taken
/// and never arrives, and nobody is told.
#[derive(Clone, Default)]
pub struct Cut {
    /// From the client to the daemon.
    pub up: Arc<AtomicBool>,
    /// From the daemon to the client.
    pub down: Arc<AtomicBool>,
}

impl Cut {
    pub fn both(&self) {
        self.up.store(true, Ordering::Release);
        self.down.store(true, Ordering::Release);
    }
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
fn carry(mut from: UnixStream, mut to: UnixStream, link: Link, cut: Arc<AtomicBool>) {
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
            if cut.load(Ordering::Acquire) {
                continue;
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

/// A stream to the daemon whose every byte, there and back, goes over
/// `link`.
pub fn stream_over(daemon: &Daemon, link: Link) -> (UnixStream, Cut) {
    let (ours, theirs) = UnixStream::pair().expect("a socket pair");
    let far = UnixStream::connect(daemon.dirs.socket()).expect("the daemon's socket");
    let cut = Cut::default();
    carry(theirs.try_clone().unwrap(), far.try_clone().unwrap(), link, cut.up.clone());
    carry(far, theirs, link, cut.down.clone());
    (ours, cut)
}

/// A client over `link`: a window on another machine.
pub fn connect_over(daemon: &Daemon, link: Link) -> Peer {
    let (stream, _) = stream_over(daemon, link);
    peer(
        molf_client::over(stream, Encoding::MessagePack, ClientHello::new("test-afar", Role::WindowAfar))
            .expect("connect"),
    )
}
