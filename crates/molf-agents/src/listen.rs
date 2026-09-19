//! The hooks socket.
//!
//! Every hook of every agent in every session connects here, writes one line
//! and leaves. DM15 asks two things of this place that pull in different
//! directions:
//!
//! - **no head-of-line blocking** — a client that connects and never finishes
//!   its line must not delay anybody else's event;
//! - (implied by what the events mean) **order** — `Stop` after the last
//!   `PostToolUse` must reach the daemon in that order, or a session is left
//!   "working" forever.
//!
//! A thread per connection gives the first and loses the second: two threads
//! race to deliver. A queue in arrival order gives the second and loses the
//! first. So it is one thread and `poll(2)` over non-blocking sockets: nobody
//! is waited for, and ready connections are served oldest first. That is enough
//! for order, because both CLIs wait for a hook to exit before they go on —
//! when hook N+1 connects, the line of hook N is already in its socket.
//!
//! No quotas are set here ahead of a measured need (A20): a line may be as long
//! as it is and clients as many as they are. What is kept instead is the
//! numbers — [`ListenerStats`]. The one limit is how long a connection may stay
//! open, because without it an abandoned client is a leak.
//!
//! Nothing a client sent is ever logged or put into an error: a line can carry
//! a prompt (DM15, DM16). Bad input is counted, not quoted.

use std::{
    io::{self, Read},
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::{HookEvent, adapter};

/// `molf-hook` is done within a second. A connection older than this is not a
/// hook that is slow, it is something that will never finish.
const CONNECTION_DEADLINE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListenerStats {
    pub connections: u64,
    /// Signals handed to the daemon.
    pub delivered: u64,
    /// Well-formed lines that translate to nothing: an event the adapter has no
    /// use for, an agent it does not know.
    pub ignored: u64,
    /// Lines that are not the protocol — and connections that ended in the
    /// middle of one.
    pub malformed: u64,
    /// Connections closed for staying open longer than a hook ever would.
    pub expired: u64,
    pub largest_line: usize,
    pub peak_clients: usize,
    /// The longest time from `accept` to a complete line.
    pub slowest_line: Duration,
}

pub struct ListenerHandle {
    socket: PathBuf,
    stats: Arc<Mutex<ListenerStats>>,
    wake: UnixStream,
    thread: Option<JoinHandle<()>>,
}

impl ListenerHandle {
    pub fn stats(&self) -> ListenerStats {
        *self.stats.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Stops listening and removes the socket. When this returns, `deliver`
    /// will not be called again.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        // Closing our end of the pair is the wake-up: the loop polls the other
        // end and sees it hang up.
        let _ = self.wake.shutdown(std::net::Shutdown::Both);
        let _ = thread.join();
        let _ = std::fs::remove_file(&self.socket);
    }
}

impl Drop for ListenerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Listens on `socket`. `deliver` runs on the listener's own thread, one call
/// at a time and in order; it should hand the event on and return — while it
/// runs, nothing else is read.
pub fn listen(socket: &Path, deliver: Arc<dyn Fn(HookEvent) + Send + Sync>) -> io::Result<ListenerHandle> {
    listen_with_deadline(socket, deliver, CONNECTION_DEADLINE)
}

fn listen_with_deadline(
    socket: &Path,
    deliver: Arc<dyn Fn(HookEvent) + Send + Sync>,
    deadline: Duration,
) -> io::Result<ListenerHandle> {
    // A socket file left by a daemon that died is just a name in the way.
    // Whether another *live* daemon owns it is settled by the daemon's own
    // lock long before this is called.
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    // The runtime directory is already private; this is for the day it is not.
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let (wake, woken) = UnixStream::pair()?;
    let stats = Arc::new(Mutex::new(ListenerStats::default()));

    let thread = std::thread::Builder::new().name("agent-hooks".into()).spawn({
        let stats = stats.clone();
        move || {
            Loop {
                listener,
                woken,
                clients: Vec::new(),
                stats,
                deliver,
                deadline,
            }
            .run()
        }
    })?;
    Ok(ListenerHandle {
        socket: socket.to_path_buf(),
        stats,
        wake,
        thread: Some(thread),
    })
}

struct Client {
    stream: UnixStream,
    accepted: Instant,
    /// Bytes of a line that has not ended yet.
    pending: Vec<u8>,
}

struct Loop {
    listener: UnixListener,
    woken: UnixStream,
    /// In the order they were accepted, which is the order they are served in.
    clients: Vec<Client>,
    stats: Arc<Mutex<ListenerStats>>,
    deliver: Arc<dyn Fn(HookEvent) + Send + Sync>,
    deadline: Duration,
}

impl Loop {
    fn run(mut self) {
        loop {
            let mut fds: Vec<libc::pollfd> = [self.woken.as_raw_fd(), self.listener.as_raw_fd()]
                .into_iter()
                .chain(self.clients.iter().map(|client| client.stream.as_raw_fd()))
                .map(|fd| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                })
                .collect();
            let timeout = self
                .clients
                .iter()
                .map(|client| self.deadline.saturating_sub(client.accepted.elapsed()))
                .min()
                // Rounded up, so a deadline is never polled for just before it.
                .map_or(-1, |left| left.as_millis() as libc::c_int + 1);
            // SAFETY: `fds` is a live, correctly sized array of pollfd for the
            // duration of the call, and every fd in it is owned by `self`.
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
            if ready < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            if fds[0].revents != 0 {
                return;
            }

            // Clients first, in accept order, and only then new connections:
            // whoever connects now can only be later than everyone already here.
            let readable: Vec<bool> = fds[2..].iter().map(|fd| fd.revents != 0).collect();
            let clients = std::mem::take(&mut self.clients);
            let kept: Vec<Client> = clients
                .into_iter()
                .zip(readable)
                .filter_map(|(client, is_readable)| self.serve(client, is_readable))
                .collect();
            self.clients = kept;

            if fds[1].revents != 0 {
                self.accept();
            }
        }
    }

    fn accept(&mut self) {
        while let Ok((stream, _)) = self.listener.accept() {
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            self.clients.push(Client {
                stream,
                accepted: Instant::now(),
                pending: Vec::new(),
            });
            let clients = self.clients.len();
            self.count(|stats| {
                stats.connections += 1;
                stats.peak_clients = stats.peak_clients.max(clients);
            });
        }
    }

    /// Reads what is there. Returns the client if it is to be kept.
    fn serve(&self, mut client: Client, readable: bool) -> Option<Client> {
        if readable {
            let mut chunk = [0u8; 64 * 1024];
            loop {
                match client.stream.read(&mut chunk) {
                    Ok(0) => {
                        if !client.pending.is_empty() {
                            self.count(|stats| stats.malformed += 1);
                        }
                        return None;
                    }
                    Ok(read) => {
                        client.pending.extend_from_slice(&chunk[..read]);
                        self.take_lines(&mut client);
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return None,
                }
            }
        }
        if client.accepted.elapsed() >= self.deadline {
            self.count(|stats| stats.expired += 1);
            return None;
        }
        Some(client)
    }

    fn take_lines(&self, client: &mut Client) {
        while let Some(end) = client.pending.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = client.pending.drain(..=end).collect();
            let waited = client.accepted.elapsed();
            self.count(|stats| {
                stats.largest_line = stats.largest_line.max(line.len());
                stats.slowest_line = stats.slowest_line.max(waited);
            });
            match parse(&line) {
                None => self.count(|stats| stats.malformed += 1),
                Some(events) if events.is_empty() => self.count(|stats| stats.ignored += 1),
                Some(events) => {
                    self.count(|stats| stats.delivered += events.len() as u64);
                    events.into_iter().for_each(|event| (self.deliver)(event));
                }
            }
        }
    }

    fn count(&self, change: impl FnOnce(&mut ListenerStats)) {
        change(&mut self.stats.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
    }
}

/// `None` is a line that is not the protocol; an empty list is a line that is,
/// and means nothing.
fn parse(line: &[u8]) -> Option<Vec<HookEvent>> {
    let value: Value = serde_json::from_slice(line).ok()?;
    if value.get("v")?.as_u64()? != 1 {
        return None;
    }
    let agent = value.get("agent")?.as_str()?;
    let event = value.get("event")?.as_str()?;
    let session = value.get("session")?.as_u64()?;
    let incarnation = u32::try_from(value.get("incarnation")?.as_u64()?).ok()?;
    let run = value.get("run")?.as_str()?;
    let payload = value.get("payload").unwrap_or(&Value::Null);

    let Some(adapter) = adapter::by_name(agent) else {
        return Some(Vec::new());
    };
    let events = adapter.translate(event, payload).into_iter();
    Some(
        events
            .map(|signal| HookEvent {
                session,
                incarnation,
                agent: agent.to_string(),
                run: run.to_string(),
                signal,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Signal;

    #[test]
    fn a_line_is_the_whole_address_or_nothing() {
        let good =
            br#"{"v":1,"agent":"claude","event":"Stop","session":7,"incarnation":2,"run":"41-9","payload":null}"#;
        assert_eq!(
            parse(good),
            Some(vec![HookEvent {
                session: 7,
                incarnation: 2,
                agent: "claude".into(),
                run: "41-9".into(),
                signal: Signal::Done
            }])
        );
        for bad in [
            &br#"{"v":1,"agent":"claude","event":"Stop","incarnation":2,"run":"41-9"}"#[..],
            br#"{"v":2,"agent":"claude","event":"Stop","session":7,"incarnation":2,"run":"41-9"}"#,
            br#"{"v":1,"agent":"claude","event":"Stop","session":-1,"incarnation":2,"run":"41-9"}"#,
            br#"{"v":1,"agent":"claude","event":"Stop","session":7,"incarnation":4294967296,"run":"41-9"}"#,
            br#"[1]"#,
            b"not json",
            b"",
        ] {
            assert_eq!(parse(bad), None);
        }
    }

    use std::{io::Write, sync::mpsc};

    struct Bench {
        _dir: tempfile::TempDir,
        socket: PathBuf,
        events: mpsc::Receiver<HookEvent>,
        handle: ListenerHandle,
    }

    fn bench(deadline: Duration) -> Bench {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("hooks.sock");
        let (sender, events) = mpsc::channel();
        let sender = Mutex::new(sender);
        let deliver = Arc::new(move |event| sender.lock().unwrap().send(event).unwrap());
        let handle = listen_with_deadline(&socket, deliver, deadline).unwrap();
        Bench {
            _dir: dir,
            socket,
            events,
            handle,
        }
    }

    fn line(event: &str, run: &str, payload: &str) -> String {
        format!(
            "{{\"v\":1,\"agent\":\"claude\",\"event\":\"{event}\",\"session\":7,\"incarnation\":2,\"run\":\"{run}\",\"payload\":{payload}}}\n"
        )
    }

    const SOON: Duration = Duration::from_secs(2);

    #[test]
    fn a_client_that_never_finishes_its_line_delays_nobody() {
        let bench = bench(CONNECTION_DEADLINE);
        let mut stuck = UnixStream::connect(&bench.socket).unwrap();
        stuck.write_all(br#"{"v":1,"agent":"claude","event":"St"#).unwrap();

        let started = Instant::now();
        UnixStream::connect(&bench.socket)
            .unwrap()
            .write_all(line("Stop", "41-9", "null").as_bytes())
            .unwrap();
        assert_eq!(bench.events.recv_timeout(SOON).unwrap().signal, Signal::Done);
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "waited {:?} behind a stuck client",
            started.elapsed()
        );

        // The stuck one may still finish, and is served when it does.
        stuck
            .write_all(b"op\",\"session\":7,\"incarnation\":2,\"run\":\"41-9\"}\n")
            .unwrap();
        assert_eq!(bench.events.recv_timeout(SOON).unwrap().signal, Signal::Done);
        assert_eq!(bench.handle.stats().peak_clients, 2);
    }

    #[test]
    fn events_are_delivered_in_the_order_the_hooks_ran() {
        let bench = bench(CONNECTION_DEADLINE);
        // As a CLI does it: each hook connects, writes, leaves, and only then
        // the next one starts.
        let sequence = ["UserPromptSubmit", "PreToolUse", "PostToolUse", "Stop"];
        for _ in 0..50 {
            for event in sequence {
                UnixStream::connect(&bench.socket)
                    .unwrap()
                    .write_all(line(event, "41-9", "null").as_bytes())
                    .unwrap();
            }
        }
        for round in 0..50 {
            for expected in [Signal::Working, Signal::Working, Signal::Working, Signal::Done] {
                assert_eq!(
                    bench.events.recv_timeout(SOON).unwrap().signal,
                    expected,
                    "round {round}"
                );
            }
        }
    }

    #[test]
    fn rubbish_is_counted_and_dropped_and_the_next_line_still_works() {
        let bench = bench(CONNECTION_DEADLINE);
        let mut client = UnixStream::connect(&bench.socket).unwrap();
        client.write_all(b"{\"secret prompt\": tru\n").unwrap();
        client.write_all(b"\n").unwrap();
        client.write_all(line("PreCompact", "41-9", "{}").as_bytes()).unwrap();
        client.write_all(line("Stop", "41-9", "null").as_bytes()).unwrap();
        // A connection that ends in the middle of a line.
        client.write_all(b"{\"v\":1,").unwrap();
        drop(client);

        assert_eq!(bench.events.recv_timeout(SOON).unwrap().signal, Signal::Done);
        let deadline = Instant::now() + SOON;
        while bench.handle.stats().malformed < 3 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let stats = bench.handle.stats();
        assert_eq!(
            (stats.malformed, stats.ignored, stats.delivered, stats.connections),
            (3, 1, 1, 1)
        );
    }

    #[test]
    fn a_very_long_line_is_a_line() {
        let bench = bench(CONNECTION_DEADLINE);
        let pasted = "word ".repeat(1_000_000);
        let payload = serde_json::json!({ "prompt": pasted }).to_string();
        let text = line("UserPromptSubmit", "41-9", &payload);
        let mut client = UnixStream::connect(&bench.socket).unwrap();
        // In pieces, the way a socket delivers five megabytes anyway.
        for piece in text.as_bytes().chunks(300_000) {
            client.write_all(piece).unwrap();
        }
        let Signal::Prompt { text: kept } = bench.events.recv_timeout(SOON).unwrap().signal else {
            panic!("expected the prompt first")
        };
        assert_eq!(kept.chars().count(), 256, "only the beginning of a prompt is kept");
        assert_eq!(bench.events.recv_timeout(SOON).unwrap().signal, Signal::Working);
        assert_eq!(bench.handle.stats().largest_line, text.len());
    }

    #[test]
    fn a_connection_nobody_finishes_is_closed_not_kept() {
        let bench = bench(Duration::from_millis(150));
        let mut abandoned = UnixStream::connect(&bench.socket).unwrap();
        abandoned.write_all(b"{\"v\":1").unwrap();
        let deadline = Instant::now() + SOON;
        while bench.handle.stats().expired == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(bench.handle.stats().expired, 1);
        // Closed from our side: the client sees end-of-file.
        abandoned.set_read_timeout(Some(SOON)).unwrap();
        assert_eq!(abandoned.read(&mut [0u8; 8]).unwrap(), 0);
        // And the listener is still there for the next one.
        UnixStream::connect(&bench.socket)
            .unwrap()
            .write_all(line("Stop", "41-9", "null").as_bytes())
            .unwrap();
        assert_eq!(bench.events.recv_timeout(SOON).unwrap().signal, Signal::Done);
    }

    #[test]
    fn shutdown_ends_the_thread_and_removes_the_socket() {
        let bench = bench(CONNECTION_DEADLINE);
        let _stuck = UnixStream::connect(&bench.socket).unwrap();
        let started = Instant::now();
        bench.handle.shutdown();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(!bench.socket.exists());
        assert!(UnixStream::connect(&bench.socket).is_err());
        // The callback, and the sender inside it, went with the thread.
        assert!(bench.events.recv_timeout(SOON).is_err());
    }

    #[test]
    fn a_stale_socket_file_is_replaced_and_a_path_too_long_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("hooks.sock");
        drop(UnixListener::bind(&socket).unwrap());
        assert!(socket.exists(), "a dead listener leaves its file behind");
        let handle = listen(&socket, Arc::new(|_| {})).unwrap();
        assert!(UnixStream::connect(&socket).is_ok());
        drop(handle);
        assert!(!socket.exists());

        let long = dir.path().join("x".repeat(120)).join("hooks.sock");
        std::fs::create_dir_all(long.parent().unwrap()).unwrap();
        assert!(listen(&long, Arc::new(|_| {})).is_err());
    }

    #[test]
    fn what_means_nothing_is_not_an_error() {
        let unknown_event =
            br#"{"v":1,"agent":"claude","event":"PreCompact","session":7,"incarnation":2,"run":"41-9","payload":{}}"#;
        let unknown_agent =
            br#"{"v":1,"agent":"aider","event":"Stop","session":7,"incarnation":2,"run":"41-9","payload":{}}"#;
        assert_eq!(parse(unknown_event), Some(vec![]));
        assert_eq!(parse(unknown_agent), Some(vec![]));
    }
}
