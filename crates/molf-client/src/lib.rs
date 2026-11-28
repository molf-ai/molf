//! The client half of the wire: a connection, calls that never block the
//! caller, and the stream of everything nobody asked for.
//!
//! One thread owns the socket, and never waits in a write: what is said
//! goes through `molf_proto::send::Sender` — the same on the daemon's side
//! (D360) — which sends by each message's own lane, reads on while the
//! socket is full, and ends a connection whose other side takes nothing. A
//! keystroke stuck behind an incoming screen, or behind a file, is a
//! keystroke the person feels (PR14). Replies and updates go to whoever
//! registered for them. Nothing here waits for the daemon on the caller's
//! thread unless the caller asks for exactly that, which only the command
//! line and tests do (PR15).
//!
//! What was typed outlives a connection that broke under it (`typist`,
//! D361).
//!
//! Beside the connection, the replica of a screen and what is read off it
//! (D232): what every client does with the daemon's diffs. What a client
//! decides — about its hosts, its list, its windows — is not here but
//! in `molf-core` (D249): this crate is the wire, and the way to it —
//! this machine's daemon or another host's through `ssh` (`reach`). The
//! connection itself has no tests here — every path through it is a path to
//! a daemon, and `molf-server`'s tests drive it against a real one.

pub mod connect;
pub mod daemon;
pub mod machine;
pub mod reach;
pub mod screen;
pub mod typist;
pub mod upload;

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use molf_platform::wake::{self, Waker};
use molf_proto::{
    Call, CallError, CallResult, ClientMessage, ErrorCode, Framed, InputEvent, ProtocolError, Recv, Request,
    ServerHello, ServerMessage, SessionId, Transport, Update,
    send::{self, PATIENCE},
};
use parking_lot::Mutex;

#[cfg(feature = "tls")]
pub use connect::connect_tls;
pub use connect::{connect, over};
pub use screen::{Changes, Gap, ScreenReplica, Scroller, View, grid, links, overscan, search, selection};
pub use typist::Typist;

/// What reaches the owner of the connection without having been asked for.
#[derive(Debug)]
pub enum Event {
    Update(Box<Update>),
    /// The connection is over. `intended` means the daemon said it was
    /// stopping on purpose — and then a new one must not be started (PR16).
    Closed {
        intended: bool,
    },
}

pub type Sink = Box<dyn Fn(Event) + Send>;
type ReplySlot = Box<dyn FnOnce(CallResult) + Send>;

pub struct Client {
    pub hello: ServerHello,
    outgoing: Sender<ClientMessage>,
    waker: Arc<Waker>,
    pending: Arc<Mutex<HashMap<u32, ReplySlot>>>,
    next_request: AtomicU32,
    typist: Arc<Typist>,
    alive: Arc<AtomicBool>,
    /// Set when the last handle goes away, so the thread — asleep in `poll` —
    /// can be woken to find out and close the socket.
    closing: Arc<AtomicBool>,
    /// Disconnected once the thread has said goodbye: `close` waits on it,
    /// with a deadline, rather than polling `alive`.
    ended: Mutex<Receiver<()>>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        self.waker.wake();
    }
}

impl Client {
    /// Says goodbye and waits, up to `patience`, for the thread to have said
    /// it. For a process about to exit: `exit` cuts the thread off wherever
    /// it is, and a close frame it had not written yet is a reset in the
    /// daemon's log.
    pub fn close(&self, patience: Duration) {
        self.closing.store(true, Ordering::Release);
        self.waker.wake();
        // Nothing is ever sent: the thread's end drops the sender, and that
        // is the answer.
        let _ = self.ended.lock().recv_timeout(patience);
    }
}

impl Client {
    /// Takes over a connection whose handshake is done, and starts its
    /// thread. Over whatever the connection runs on: the unix socket of the
    /// window, TLS over TCP of the phone (MB5). What is typed on it is
    /// numbered for this connection alone and lost with it — the command
    /// line's way, and the tests'.
    pub fn start<S: Transport>(framed: Framed<S>, hello: ServerHello, sink: Sink) -> Result<Arc<Self>, ProtocolError> {
        Self::start_typing(framed, hello, sink, Arc::new(Typist::passing()))
    }

    /// `start`, for a client a person types at: `typist` is the one of
    /// every connection it makes to this host, and what it kept of the
    /// last one goes to the daemon first (D361).
    pub fn start_typing<S: Transport>(
        mut framed: Framed<S>,
        hello: ServerHello,
        sink: Sink,
        typist: Arc<Typist>,
    ) -> Result<Arc<Self>, ProtocolError> {
        // From here on nothing waits in a read or in a write: the waiting
        // is `poll`'s, for both.
        framed.set_nonblocking(true)?;
        let fd = framed.raw_socket();
        let (waker, mut wake_reader) = wake::pair()?;
        let waker = Arc::new(waker);
        let (out_tx, out_rx) = channel::<ClientMessage>();
        // Before anybody holds the client: nothing typed on it can come
        // before what is sent again.
        if let Some(id) = typist.id() {
            let _ = out_tx.send(ClientMessage::Typing { typist: id });
            typist.again(&hello.run, Instant::now(), |input| {
                let _ = out_tx.send(ClientMessage::Input { input });
            });
        }
        let pending: Arc<Mutex<HashMap<u32, ReplySlot>>> = Default::default();
        let alive = Arc::new(AtomicBool::new(true));
        let closing = Arc::new(AtomicBool::new(false));
        let (said_goodbye, ended) = channel::<()>();

        let thread = Thread {
            pending: pending.clone(),
            alive: alive.clone(),
            closing: closing.clone(),
            waker: waker.clone(),
            typist: typist.clone(),
        };
        std::thread::Builder::new().name("daemon-connection".into()).spawn(move || {
            let intended = thread.run(&mut framed, fd, &out_rx, &mut wake_reader, &sink);
            thread.alive.store(false, Ordering::Release);
            drop(said_goodbye);
            // The close first: an answer cut off by it is the link's end,
            // not the daemon refusing the call — a list that never came is
            // no refused list.
            sink(Event::Closed { intended });
            // Whoever is still waiting for an answer gets one: the outcome
            // of their call is unknown, and that is what they are told —
            // never silence, and never an invitation to retry (PR16). Not
            // under the lock: a slot may call in again.
            let slots: Vec<ReplySlot> = thread.pending.lock().drain().map(|(_, slot)| slot).collect();
            for slot in slots {
                slot(CallResult::Error(CallError::new(ErrorCode::Unknown).with_message("connection closed")));
            }
        })?;

        Ok(Arc::new(Self {
            hello,
            outgoing: out_tx,
            waker,
            pending,
            next_request: AtomicU32::new(1),
            typist,
            alive,
            closing,
            ended: Mutex::new(ended),
        }))
    }

    pub fn is_connected(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn enqueue(&self, message: ClientMessage) -> bool {
        let sent = self.is_connected() && self.outgoing.send(message).is_ok();
        if sent {
            self.waker.wake();
        }
        sent
    }

    /// A call whose answer is handed to `on_reply`, on the connection's
    /// thread. The building block for the ones below. Calls reach the
    /// daemon in the order made — but for the pieces of an upload, which
    /// any later call may overtake (`molf_proto::Lane::Bulk`): whoever
    /// needs a piece there first waits for its answer.
    pub fn request_with(&self, call: Call, on_reply: impl FnOnce(CallResult) + Send + 'static) {
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        self.pending.lock().insert(id, Box::new(on_reply));
        if self.enqueue(ClientMessage::Request(Request { id, call })) {
            return;
        }
        // Taken out before it is called: a slot may call in again.
        let slot = self.pending.lock().remove(&id);
        if let Some(slot) = slot {
            slot(CallResult::Error(CallError::failed("not connected")));
        }
    }

    /// A call to `await`. Dropping the receiver abandons the wait, not the
    /// call: whatever the daemon had accepted still happens (PR15).
    pub fn request(&self, call: Call) -> oneshot::Receiver<CallResult> {
        let (tx, rx) = oneshot::channel();
        self.request_with(call, move |result| {
            let _ = tx.send(result);
        });
        rx
    }

    /// A call whose answer nobody reads: the daemon still answers, and the
    /// answer is dropped here.
    pub fn send(&self, call: Call) {
        self.request_with(call, drop);
    }

    /// Blocks the calling thread. For the command line, tests and background
    /// threads — never for a handler of the interface (PR15).
    pub fn call_blocking(&self, call: Call, wait: Duration) -> CallResult {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.request_with(call, move |result| {
            let _ = tx.send(result);
        });
        rx.recv_timeout(wait).unwrap_or_else(|_| {
            // Gave up waiting. That says nothing about what the daemon did.
            CallResult::Error(CallError::new(ErrorCode::Unknown).with_message("no answer in time"))
        })
    }

    /// Input for a session. Returns the id a rejection would name (PR12).
    /// On a connection already gone it is still the typist's: kept for the
    /// next one, if a person types here (D361).
    pub fn input(&self, session: SessionId, incarnation: u32, event: InputEvent) -> u64 {
        self.typist.typed(session, incarnation, event, Instant::now(), |input| {
            self.enqueue(ClientMessage::Input { input });
        })
    }
}

struct Thread {
    pending: Arc<Mutex<HashMap<u32, ReplySlot>>>,
    alive: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
    waker: Arc<Waker>,
    typist: Arc<Typist>,
}

impl Thread {
    /// Returns whether the daemon announced that it was stopping on purpose.
    fn run<S: Transport>(
        &self,
        framed: &mut Framed<S>,
        fd: molf_proto::RawSocket,
        outgoing: &Receiver<ClientMessage>,
        wake_reader: &mut wake::WakeReader,
        sink: &Sink,
    ) -> bool {
        let mut intended = false;
        let ended = self.serve(framed, fd, outgoing, wake_reader, sink, &mut intended);
        // The kind of failure, never what was in the frames. A daemon that
        // said it was leaving drops the socket without a close frame; that
        // is the end announced, not one worth a warning.
        if let Err(error) = ended
            && !matches!(error, ProtocolError::Closed)
            && !intended
        {
            tracing::warn!("connection ended: {error}");
        }
        intended
    }

    /// The loop, until the connection ends: `Ok` when nobody wants it any
    /// more, `Err` with what ended it otherwise.
    fn serve<S: Transport>(
        &self,
        framed: &mut Framed<S>,
        fd: molf_proto::RawSocket,
        outgoing: &Receiver<ClientMessage>,
        wake_reader: &mut wake::WakeReader,
        sink: &Sink,
        intended: &mut bool,
    ) -> Result<(), ProtocolError> {
        let mut sender = send::Sender::new(PATIENCE, Instant::now());
        loop {
            // Nobody holds the client any more: nobody wants this connection.
            if self.closing.load(Ordering::Acquire) {
                framed.close();
                return Ok(());
            }
            // Outgoing first (PR14).
            loop {
                match outgoing.try_recv() {
                    Ok(message) => {
                        sender.queue(framed, &message)?;
                        // Out as it is queued while the socket has room:
                        // the first of many does not wait for the last to
                        // be encoded.
                        if !sender.blocked() {
                            self.pump(&mut sender, framed)?;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    // The `Client` was dropped: nobody wants this connection.
                    Err(TryRecvError::Disconnected) => return Ok(()),
                }
            }
            self.pump(&mut sender, framed)?;
            loop {
                match framed.recv::<ServerMessage>()? {
                    Recv::Message(ServerMessage::Reply(reply)) => {
                        sender.answered(reply.id, Instant::now());
                        // A caller that gave up is normal, so a missing slot
                        // is not an error.
                        let slot = self.pending.lock().remove(&reply.id);
                        if let Some(slot) = slot {
                            slot(reply.result);
                        }
                    }
                    // The typist's, and nobody else's news.
                    Recv::Message(ServerMessage::Update(Update::InputTaken { upto })) => self.typist.taken(upto),
                    Recv::Message(ServerMessage::Update(update)) => {
                        if matches!(update, Update::ShuttingDown) {
                            *intended = true;
                        }
                        // The daemon waits for this before the next screen
                        // (D144): it is said now, not after whatever the
                        // interface does with the screen, and its lane
                        // takes it past whatever waits to be sent.
                        if let Update::Screen { delta } = &update {
                            let ack = ClientMessage::Ack { session: delta.session, generation: delta.generation };
                            sender.queue(framed, &ack)?;
                        }
                        sink(Event::Update(Box::new(update)));
                    }
                    Recv::Message(ServerMessage::Hello(_)) => {}
                    Recv::Idle => break,
                }
                // A keystroke typed while a burst of screens is being read
                // does not wait for the burst to end, nor does an ack.
                if let Ok(message) = outgoing.try_recv() {
                    sender.queue(framed, &message)?;
                }
                self.pump(&mut sender, framed)?;
            }
            // What was read may have made room: an answer for a piece.
            self.pump(&mut sender, framed)?;
            let now = Instant::now();
            let io = wake_reader.wait_io(fd, sender.blocked(), &self.waker, sender.patience_left(now))?;
            if io.writable {
                sender.writable(Instant::now());
            }
        }
    }

    /// Writes what the socket takes, and tells whoever waited for the
    /// answers to pieces that were dropped unsent.
    fn pump<S: Transport>(&self, sender: &mut send::Sender, framed: &mut Framed<S>) -> Result<(), ProtocolError> {
        sender.pump(framed, Instant::now())?;
        for id in sender.take_voided() {
            // Taken out before it is called: a slot may call in again.
            let slot = self.pending.lock().remove(&id);
            if let Some(slot) = slot {
                slot(CallResult::Error(CallError::failed("upload cancelled")));
            }
        }
        Ok(())
    }
}
