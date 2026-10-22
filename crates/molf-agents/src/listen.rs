//! The hooks socket.
//!
//! **One connection is one event.** `molf-hook` connects, writes a header —
//! one line of JSON with the protocol version and the address — then the
//! CLI's payload as it came, and closes:
//!
//! ```text
//! {"v":2,"agent":"claude","event":"Stop","session":7,"incarnation":2,"run":"4711-1726740000"}\n
//! <payload bytes until end of file>
//! ```
//!
//! The payload is never spliced into the header. It is parsed on its own, and
//! whatever it contains — a line break, broken JSON, a `"session"` key of its
//! own — cannot touch the address or lose the event: a payload that is not
//! JSON is read as none. End of file is the only frame, so there is nothing to
//! escape and nothing to scan for.
//!
//! **The version** is there to fail closed, not to negotiate. The hook binary
//! ships with the daemon, and hooks name a link the daemon re-points at its own
//! `molf-hook` whenever it starts, so a daemon only ever hears its own hook.
//! The one mismatch possible is an old daemon still running while the binary
//! under that link was replaced in place by a newer one; that daemon rejects
//! what it does not understand and the session shows presence only until the
//! daemon restarts. No older version is read here, for the same reason.
//!
//! DM15 asks two things of this place that pull in different directions:
//!
//! - **no head-of-line blocking** — a client that connects and never finishes
//!   must not delay anybody else's event;
//! - (implied by what the events mean) **order** — `Stop` after the last
//!   `PostToolUse` must reach the daemon in that order, or a session is left
//!   "working" forever.
//!
//! A thread per connection gives the first and loses the second: two threads
//! race to deliver. A queue in arrival order gives the second and loses the
//! first. So it is one thread and `poll(2)` over non-blocking sockets: nobody
//! is waited for, and ready connections are served oldest first. That is enough
//! for order, because both CLIs wait for a hook to exit before they go on, and
//! the hook shuts its connection down for writing before it exits — when hook
//! N+1 connects, all of hook N, end of file included, is already in its socket.
//! (A shutdown and not merely a close: a close is final only once every copy
//! of the descriptor is gone, and a process that forks has copies.)
//!
//! No quotas are set here ahead of a measured need (A20): a payload may be as
//! long as it is and clients as many as they are. The one limit is how long a
//! connection may stay open, because without it an abandoned client is a leak.
//!
//! **Who may talk here.** Anyone who can connect is believed: the address is
//! not a secret, and nothing proves an event came from a hook. What keeps
//! strangers out is the runtime directory the socket lives in, which the daemon
//! creates private to the user (0700) before anything is bound in it. So the
//! trust model is "same user": a process of that user can make a session show
//! a state or take a name from a prompt, and nothing more — it could as well
//! type into the terminal.
//!
//! Nothing a client sent is ever logged or put into an error: a payload can
//! carry a prompt (DM15, DM16). Bad input is dropped, not quoted.

use std::{
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::Value;

use crate::{Agent, HookEvent};

/// The header's `v`; `molf-hook` writes the same number.
const VERSION: u32 = 2;

/// `molf-hook` is done within a second. A connection older than this is not a
/// hook that is slow, it is something that will never finish.
const CONNECTION_DEADLINE: Duration = Duration::from_secs(10);

const NO_CONTENT: &[u8] = b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

pub struct ListenerHandle {
    socket: PathBuf,
    wake: UnixStream,
    /// Seen by the loop before every delivery. The wake-up alone ends the
    /// loop only at its next `poll`: stopped from inside `deliver`, the rest
    /// of the pass would still be delivered.
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ListenerHandle {
    /// Stops listening and removes the socket. When this returns, `deliver`
    /// will not be called again.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        self.stopped.store(true, Ordering::Release);
        // Closing our end of the pair is the wake-up: the loop polls the other
        // end and sees it hang up.
        let _ = self.wake.shutdown(std::net::Shutdown::Both);
        // `deliver` may hold the last reference to whatever owns this handle,
        // and then the handle is dropped on the listener's own thread. The
        // loop ends on the wake-up above; joining itself would only panic.
        if thread.thread().id() != std::thread::current().id() {
            let _ = thread.join();
        }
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
pub fn listen(socket: &Path, deliver: impl FnMut(HookEvent) + Send + 'static) -> io::Result<ListenerHandle> {
    listen_with_deadline(socket, Box::new(deliver), CONNECTION_DEADLINE)
}

fn listen_with_deadline(
    socket: &Path,
    deliver: Box<dyn FnMut(HookEvent) + Send>,
    deadline: Duration,
) -> io::Result<ListenerHandle> {
    // A socket file left by a daemon that died is just a name in the way.
    // Whether another *live* daemon owns it is settled by the daemon's own
    // lock long before this is called.
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    // Not what keeps others out — between `bind` and this the socket has the
    // umask's mode, and only the private directory covers that moment (see
    // the module doc). It says the same thing on the file itself, for anyone
    // who moves the socket somewhere less private.
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let (wake, woken) = UnixStream::pair()?;
    let stopped = Arc::new(AtomicBool::new(false));
    let seen_stopped = stopped.clone();

    let thread = std::thread::Builder::new()
        .name("agent-hooks".into())
        .spawn(move || Loop { listener, woken, clients: Vec::new(), deliver, deadline, stopped: seen_stopped }.run())?;
    Ok(ListenerHandle { socket: socket.to_path_buf(), wake, stopped, thread: Some(thread) })
}

struct Client {
    stream: UnixStream,
    accepted: Instant,
    /// Everything received so far; the event is complete at end of file.
    received: Vec<u8>,
}

struct Loop {
    listener: UnixListener,
    woken: UnixStream,
    /// In the order they were accepted, which is the order they are served in.
    clients: Vec<Client>,
    deliver: Box<dyn FnMut(HookEvent) + Send>,
    deadline: Duration,
    stopped: Arc<AtomicBool>,
}

impl Loop {
    fn run(mut self) {
        loop {
            let mut fds: Vec<libc::pollfd> = [self.woken.as_raw_fd(), self.listener.as_raw_fd()]
                .into_iter()
                .chain(self.clients.iter().map(|client| client.stream.as_raw_fd()))
                .map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 })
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
            self.clients = clients
                .into_iter()
                .zip(readable)
                .filter_map(|(client, is_readable)| self.serve(client, is_readable))
                .collect();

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
            self.clients.push(Client { stream, accepted: Instant::now(), received: Vec::new() });
        }
    }

    /// Reads what is there. Returns the client if it is to be kept.
    fn serve(&mut self, mut client: Client, readable: bool) -> Option<Client> {
        if readable {
            let mut chunk = [0u8; 64 * 1024];
            loop {
                match client.stream.read(&mut chunk) {
                    Ok(0) => {
                        self.deliver_all(&client.received);
                        return None;
                    }
                    Ok(read) => {
                        client.received.extend_from_slice(&chunk[..read]);
                        if let Some(body) = http_body(&client.received) {
                            self.deliver_all(body);
                            let _ = client.stream.write_all(NO_CONTENT);
                            return None;
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return None,
                }
            }
        }
        (client.accepted.elapsed() < self.deadline).then_some(client)
    }

    fn deliver_all(&mut self, message: &[u8]) {
        for event in parse(message) {
            if self.stopped.load(Ordering::Acquire) {
                break;
            }
            (self.deliver)(event);
        }
    }
}

fn http_body(received: &[u8]) -> Option<&[u8]> {
    if !received.starts_with(b"POST ") {
        return None;
    }
    let end = received.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
    let length = std::str::from_utf8(&received[..end]).ok()?.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().ok()).flatten()
    })?;
    received.get(end..end + length)
}

#[derive(Deserialize)]
struct Envelope {
    v: u32,
    agent: String,
    event: String,
    session: u64,
    incarnation: u32,
    run: String,
}

/// One connection's bytes into signals. Anything that is not the protocol, and
/// anything that is but means nothing, is an empty list: either way there is
/// nothing to tell the daemon, and nothing to log (see the module doc).
fn parse(message: &[u8]) -> Vec<HookEvent> {
    let Some(end) = message.iter().position(|&byte| byte == b'\n') else {
        return Vec::new();
    };
    let (header, payload) = (&message[..end], &message[end + 1..]);
    let Ok(envelope) = serde_json::from_slice::<Envelope>(header) else {
        return Vec::new();
    };
    if envelope.v != VERSION {
        return Vec::new();
    }
    let Some(agent) = Agent::from_name(&envelope.agent) else {
        return Vec::new();
    };
    // Cut short by the hook's deadline, or never JSON to begin with: the event
    // loses its details, not itself. Its name alone says most of it.
    let payload = serde_json::from_slice(payload).unwrap_or(Value::Null);
    agent
        .translate(&envelope.event, &payload)
        .into_iter()
        .map(|signal| HookEvent {
            session: envelope.session,
            incarnation: envelope.incarnation,
            agent,
            run: envelope.run.clone(),
            signal,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{io::Write, sync::mpsc};

    use super::*;
    use crate::Signal;

    fn header(event: &str) -> String {
        format!(r#"{{"v":2,"agent":"claude","event":"{event}","session":7,"incarnation":2,"run":"41-9"}}"#)
    }

    fn message(event: &str, payload: &str) -> String {
        format!("{}\n{payload}", header(event))
    }

    fn done() -> HookEvent {
        HookEvent { session: 7, incarnation: 2, agent: Agent::Claude, run: "41-9".into(), signal: Signal::Done }
    }

    #[test]
    fn the_header_is_the_whole_address_or_nothing() {
        assert_eq!(parse(message("Stop", "").as_bytes()), vec![done()]);
        for bad in [
            r#"{"v":2,"agent":"claude","event":"Stop","incarnation":2,"run":"41-9"}"#,
            r#"{"v":1,"agent":"claude","event":"Stop","session":7,"incarnation":2,"run":"41-9"}"#,
            r#"{"v":2,"agent":"claude","event":"Stop","session":-1,"incarnation":2,"run":"41-9"}"#,
            r#"{"v":2,"agent":"claude","event":"Stop","session":7,"incarnation":4294967296,"run":"41-9"}"#,
            // serde_json would keep the last of two keys; the header refuses.
            r#"{"v":2,"agent":"claude","event":"Stop","session":7,"session":99,"incarnation":2,"run":"41-9"}"#,
            "[1]",
            "not json",
            "",
        ] {
            assert_eq!(parse(format!("{bad}\n").as_bytes()), vec![], "{bad}");
        }
        // A header that never ended is not a header.
        assert_eq!(parse(header("Stop").as_bytes()), vec![]);
    }

    #[test]
    fn a_payload_cannot_readdress_or_lose_its_event() {
        // What splicing the payload into one line of JSON would have turned
        // into `"session":99`.
        let hostile = r#"{"x":1},"session":99,"y":{}"#;
        assert_eq!(parse(message("Stop", hostile).as_bytes()), vec![done()]);
        // Broken, pretty-printed, cut off: the event still goes.
        for payload in ["{\"half\":", "{\n  \"reason\": \"x\"\r\n}\n", "Traceback (most recent call last):"] {
            assert_eq!(parse(message("Stop", payload).as_bytes()), vec![done()], "{payload}");
        }
        let [Signal::Prompt { text }, Signal::Working] =
            &parse(message("UserPromptSubmit", "{\n\"prompt\": \"two\\nlines\"\n}").as_bytes())
                .into_iter()
                .map(|event| event.signal)
                .collect::<Vec<_>>()[..]
        else {
            panic!("expected a prompt and work")
        };
        assert_eq!(text, "two\nlines");
    }

    #[test]
    fn what_means_nothing_is_nothing() {
        assert_eq!(parse(message("PreCompact", "{}").as_bytes()), vec![]);
        let aider = r#"{"v":2,"agent":"aider","event":"Stop","session":7,"incarnation":2,"run":"41-9"}"#;
        assert_eq!(parse(format!("{aider}\n{{}}").as_bytes()), vec![]);
    }

    struct Bench {
        _dir: tempfile::TempDir,
        socket: PathBuf,
        events: mpsc::Receiver<HookEvent>,
        handle: ListenerHandle,
    }

    fn connect_past_a_full_backlog(socket: &Path) -> UnixStream {
        let deadline = Instant::now() + PATIENCE;
        loop {
            match UnixStream::connect(socket) {
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                connected => return connected.unwrap(),
            }
        }
    }

    fn bench(deadline: Duration) -> Bench {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("hooks.sock");
        let (sender, events) = mpsc::channel();
        let deliver = Box::new(move |event| sender.send(event).unwrap());
        let handle = listen_with_deadline(&socket, deliver, deadline).unwrap();
        Bench { _dir: dir, socket, events, handle }
    }

    impl Bench {
        /// As a hook does it: connect, write, shut down. Dropping the stream
        /// would not do: a test next door that forks copies it into a child,
        /// and end of file then waits for that child's `exec`.
        fn send(&self, message: &str) {
            let mut stream = connect_past_a_full_backlog(&self.socket);
            stream.write_all(message.as_bytes()).unwrap();
            stream.shutdown(std::net::Shutdown::Write).unwrap();
        }

        fn next(&self) -> Signal {
            self.events.recv_timeout(PATIENCE).unwrap().signal
        }
    }

    /// Long enough for a loaded machine; nothing here waits for it unless it
    /// is about to fail.
    const PATIENCE: Duration = Duration::from_secs(10);
    const NEVER: Duration = Duration::from_secs(3600);

    #[test]
    fn a_client_that_never_finishes_delays_nobody() {
        // A connection that is never given up on: if it held the line, the
        // event behind it would not arrive at all.
        let bench = bench(NEVER);
        let mut stuck = UnixStream::connect(&bench.socket).unwrap();
        stuck.write_all(br#"{"v":2,"agent":"claude","event":"St"#).unwrap();

        bench.send(&message("Stop", ""));
        assert_eq!(bench.next(), Signal::Done);

        // The stuck one may still finish, and is served when it does.
        stuck.write_all(b"op\",\"session\":7,\"incarnation\":2,\"run\":\"41-9\"}\n").unwrap();
        stuck.shutdown(std::net::Shutdown::Write).unwrap();
        assert_eq!(bench.next(), Signal::Done);
    }

    #[test]
    fn a_plugins_request_is_a_hook_event_answered_on_the_open_connection() {
        let bench = bench(CONNECTION_DEADLINE);
        let body = message("turn.complete", r#"{"reason":"aborted"}"#);
        let (head, tail) = body.split_at(body.len() / 2);
        let mut stream = connect_past_a_full_backlog(&bench.socket);
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        write!(stream, "POST /hook HTTP/1.1\r\nHost: molf\r\nContent-Length: {}\r\n\r\n{head}", body.len()).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        stream.write_all(tail.as_bytes()).unwrap();
        assert_eq!(bench.next(), Signal::Idle);
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 204"), "{answer}");

        bench.send(&message("Stop", ""));
        assert_eq!(bench.next(), Signal::Done);
    }

    #[test]
    fn events_are_delivered_in_the_order_the_hooks_ran() {
        let bench = bench(CONNECTION_DEADLINE);
        let sequence = ["UserPromptSubmit", "PreToolUse", "PostToolUse", "Stop"];
        for _ in 0..50 {
            for event in sequence {
                bench.send(&message(event, ""));
            }
        }
        for round in 0..50 {
            for expected in [Signal::Working, Signal::Working, Signal::Working, Signal::Done] {
                assert_eq!(bench.next(), expected, "round {round}");
            }
        }
    }

    #[test]
    fn rubbish_is_dropped_and_the_next_client_still_works() {
        let bench = bench(CONNECTION_DEADLINE);
        bench.send("{\"secret prompt\": tru\n");
        bench.send("");
        bench.send(&message("PreCompact", "{}"));
        // A connection that ends in the middle of its header.
        bench.send("{\"v\":2,");
        // Served in order, so anything the rubbish had produced would come
        // before this.
        bench.send(&message("Stop", ""));
        assert_eq!(bench.next(), Signal::Done);
    }

    #[test]
    fn a_very_long_payload_is_a_payload() {
        let bench = bench(CONNECTION_DEADLINE);
        let pasted = "word ".repeat(1_000_000);
        let payload = serde_json::json!({ "prompt": pasted }).to_string();
        let text = message("UserPromptSubmit", &payload);
        let mut client = UnixStream::connect(&bench.socket).unwrap();
        // In pieces, the way a socket delivers five megabytes anyway.
        for piece in text.as_bytes().chunks(300_000) {
            client.write_all(piece).unwrap();
        }
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let Signal::Prompt { text: kept } = bench.next() else { panic!("expected the prompt first") };
        assert_eq!(kept.chars().count(), 256, "only the beginning of a prompt is kept");
        assert_eq!(bench.next(), Signal::Working);
    }

    #[test]
    fn a_connection_nobody_finishes_is_closed_not_kept() {
        let bench = bench(Duration::from_millis(150));
        let mut abandoned = UnixStream::connect(&bench.socket).unwrap();
        abandoned.write_all(b"{\"v\":2").unwrap();
        // Closed from our side: the client sees end-of-file.
        abandoned.set_read_timeout(Some(PATIENCE)).unwrap();
        assert_eq!(abandoned.read(&mut [0u8; 8]).unwrap(), 0);
        // And the listener is still there for the next one.
        bench.send(&message("Stop", ""));
        assert_eq!(bench.next(), Signal::Done);
    }

    #[test]
    fn shutdown_ends_the_thread_and_removes_the_socket() {
        let bench = bench(NEVER);
        let _stuck = UnixStream::connect(&bench.socket).unwrap();
        bench.handle.shutdown();
        assert!(!bench.socket.exists());
        assert!(UnixStream::connect(&bench.socket).is_err());
        // The callback, and the sender inside it, went with the thread.
        assert!(bench.events.recv().is_err());
    }

    #[test]
    fn a_stale_socket_file_is_replaced_and_a_path_too_long_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("hooks.sock");
        drop(UnixListener::bind(&socket).unwrap());
        assert!(socket.exists(), "a dead listener leaves its file behind");
        let handle = listen(&socket, |_| {}).unwrap();
        assert!(UnixStream::connect(&socket).is_ok());
        drop(handle);
        assert!(!socket.exists());

        let long = dir.path().join("x".repeat(120)).join("hooks.sock");
        std::fs::create_dir_all(long.parent().unwrap()).unwrap();
        assert!(listen(&long, |_| {}).is_err());
    }

    #[test]
    fn a_handle_dropped_by_its_own_callback_does_not_join_itself() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("hooks.sock");
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None::<ListenerHandle>));
        let (sender, dropped) = mpsc::channel();
        let handle = listen(&socket, {
            let slot = slot.clone();
            move |_| {
                drop(slot.lock().unwrap().take());
                let _ = sender.send(());
            }
        })
        .unwrap();
        *slot.lock().unwrap() = Some(handle);
        UnixStream::connect(&socket).unwrap().write_all(message("Stop", "").as_bytes()).unwrap();
        dropped.recv_timeout(PATIENCE).unwrap();
        assert!(!socket.exists());
    }

    /// Stopped from inside `deliver`, nothing more is delivered — not even
    /// what the same pass had already read from another hook.
    #[test]
    fn nothing_is_delivered_after_a_stop_from_inside_deliver() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("hooks.sock");
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None::<ListenerHandle>));
        let (go, gate) = mpsc::channel::<()>();
        let (sender, delivered) = mpsc::channel();
        let mut calls = 0;
        let handle = listen(&socket, {
            let slot = slot.clone();
            move |_| {
                calls += 1;
                let _ = sender.send(calls);
                match calls {
                    // Held until the next two hooks have finished writing:
                    // they are then read in one pass.
                    1 => gate.recv_timeout(PATIENCE).unwrap(),
                    2 => drop(slot.lock().unwrap().take()),
                    _ => {}
                }
            }
        })
        .unwrap();
        *slot.lock().unwrap() = Some(handle);
        let send = || {
            let mut stream = UnixStream::connect(&socket).unwrap();
            stream.write_all(message("Stop", "").as_bytes()).unwrap();
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            stream
        };
        let _first = send();
        assert_eq!(delivered.recv_timeout(PATIENCE).unwrap(), 1);
        let _later = [send(), send()];
        go.send(()).unwrap();
        assert_eq!(delivered.recv_timeout(PATIENCE).unwrap(), 2);
        assert!(delivered.recv_timeout(Duration::from_millis(300)).is_err(), "delivered after the stop");
    }
}
