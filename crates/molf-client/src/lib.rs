//! The client half of the wire: a connection, calls that never block the
//! caller, and the stream of everything nobody asked for.
//!
//! One thread owns the socket. It sends what is queued *before* it reads — a
//! keystroke stuck behind an incoming screen is a keystroke the person feels
//! (PR14) — and hands replies and updates to whoever registered for them.
//! What it sends goes in two lanes (D359): everything a person waits for
//! first, and the pieces of a file or a recording after it, only as many
//! unanswered as the link carries in a moment (`pace`).
//! Nothing here waits for the daemon on the caller's thread unless the caller
//! asks for exactly that, which only the command line and tests do (PR15).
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
pub mod pace;
pub mod reach;
pub mod screen;
pub mod upload;

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use molf_platform::wake::{self, Ready, Waker};
use molf_proto::{
    Call, CallError, CallResult, ClientMessage, ErrorCode, Framed, Input, InputEvent, ProtocolError, Recv, Request,
    ServerHello, ServerMessage, SessionId, Transport, Update,
};
use parking_lot::Mutex;

#[cfg(feature = "tls")]
pub use connect::connect_tls;
pub use connect::{connect, over};
pub use screen::{Changes, Gap, ScreenReplica, Scroller, View, grid, links, overscan, search, selection};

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
    next_input: AtomicU64,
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
    /// window, TLS over TCP of the phone (MB5).
    pub fn start<S: Transport>(
        mut framed: Framed<S>,
        hello: ServerHello,
        sink: Sink,
    ) -> Result<Arc<Self>, ProtocolError> {
        // The waiting is `poll`'s; reads only take what is there (try_recv).
        framed.set_read_timeout(None)?;
        let fd = framed.raw_socket();
        let (waker, mut wake_reader) = wake::pair()?;
        let waker = Arc::new(waker);
        let (out_tx, out_rx) = channel::<ClientMessage>();
        let pending: Arc<Mutex<HashMap<u32, ReplySlot>>> = Default::default();
        let alive = Arc::new(AtomicBool::new(true));
        let closing = Arc::new(AtomicBool::new(false));
        let (said_goodbye, ended) = channel::<()>();

        let thread =
            Thread { pending: pending.clone(), alive: alive.clone(), closing: closing.clone(), waker: waker.clone() };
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
            next_input: AtomicU64::new(1),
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
    /// daemon in the order made — but for the pieces of an upload
    /// (`FileChunk`), which any later call may overtake (`Lanes`).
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
    pub fn input(&self, session: SessionId, incarnation: u32, event: InputEvent) -> u64 {
        let id = self.next_input.fetch_add(1, Ordering::Relaxed);
        self.enqueue(ClientMessage::Input { input: Input(id, session, incarnation, event) });
        id
    }
}

struct Thread {
    pending: Arc<Mutex<HashMap<u32, ReplySlot>>>,
    alive: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
    waker: Arc<Waker>,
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
        let mut lanes = Lanes { pending: &self.pending, bulk: VecDeque::new(), pace: pace::Pace::default() };
        loop {
            // Nobody holds the client any more: nobody wants this connection.
            if self.closing.load(Ordering::Acquire) {
                framed.close();
                return intended;
            }
            // Outgoing first (PR14).
            loop {
                match outgoing.try_recv() {
                    Ok(message) => {
                        if let Err(error) = lanes.take(framed, message) {
                            tracing::warn!("connection ended on send: {error}");
                            return intended;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    // The `Client` was dropped: nobody wants this connection.
                    Err(TryRecvError::Disconnected) => return intended,
                }
            }
            // One piece, and then a look at what came and at what was
            // typed meanwhile: the write of a piece is the one thing here
            // a keystroke cannot overtake.
            if let Err(error) = lanes.send_a_piece(framed) {
                tracing::warn!("connection ended on send: {error}");
                return intended;
            }
            loop {
                match framed.try_recv::<ServerMessage>() {
                    Ok(Recv::Message(ServerMessage::Reply(reply))) => {
                        // A caller that gave up is normal, so a missing slot
                        // is not an error.
                        lanes.pace.answered(reply.id, Instant::now());
                        let slot = self.pending.lock().remove(&reply.id);
                        if let Some(slot) = slot {
                            slot(reply.result);
                        }
                    }
                    Ok(Recv::Message(ServerMessage::Update(update))) => {
                        if matches!(update, Update::ShuttingDown) {
                            intended = true;
                        }
                        // The daemon waits for this before the next screen
                        // (D144): it goes out now, not behind whatever the
                        // interface does with the screen.
                        if let Update::Screen { delta } = &update {
                            let ack = ClientMessage::Ack { session: delta.session, generation: delta.generation };
                            if let Err(error) = framed.send(&ack) {
                                tracing::warn!("connection ended on send: {error}");
                                return intended;
                            }
                        }
                        sink(Event::Update(Box::new(update)));
                    }
                    Ok(Recv::Message(_)) => {}
                    Ok(Recv::Idle) => break,
                    Err(error) => {
                        // The kind of failure, never what was in the frames.
                        // A daemon that said it was leaving drops the socket
                        // without a close frame; that is the end announced,
                        // not one worth a warning.
                        if !matches!(error, ProtocolError::Closed) && !intended {
                            tracing::warn!("connection ended: {error}");
                        }
                        return intended;
                    }
                }
                // A keystroke typed while a burst of screens is being read
                // does not wait for the burst to end.
                if let Ok(message) = outgoing.try_recv()
                    && let Err(error) = lanes.take(framed, message)
                {
                    tracing::warn!("connection ended on send: {error}");
                    return intended;
                }
            }
            // A piece that may go is not waited with: the socket was read
            // dry, and the next turn sends it.
            if lanes.a_piece_may_go() {
                continue;
            }
            match wake_reader.wait(fd, &self.waker, None) {
                Ok(Ready::Socket | Ready::Woken | Ready::Timeout) => {}
                Err(error) => {
                    tracing::warn!("connection ended on wait: {error}");
                    return intended;
                }
            }
        }
    }
}

/// A piece of a file or of a recording, waiting for room on the link.
struct Piece {
    id: u32,
    upload: u64,
    bytes: usize,
    message: ClientMessage,
}

/// What the connection's thread sends, in two lanes (D359). Everything but
/// the pieces of an upload goes out the moment the thread has it, in the
/// order it was asked; the pieces wait here and go one at a time while
/// `pace` has room for them. Which lane a message takes is read off the
/// message, so nobody who calls can get it wrong.
///
/// A call made after a piece may therefore reach the daemon before it:
/// whoever needs the piece there first waits for its answer, as
/// `upload` does before it ends a file or asks for a recording's text.
struct Lanes<'a> {
    pending: &'a Mutex<HashMap<u32, ReplySlot>>,
    bulk: VecDeque<Piece>,
    pace: pace::Pace,
}

impl Lanes<'_> {
    /// A message from a caller: on the wire now, or — a piece — in line.
    fn take<S: Transport>(&mut self, framed: &mut Framed<S>, message: ClientMessage) -> Result<(), ProtocolError> {
        let piece = match &message {
            ClientMessage::Request(Request { id, call: Call::FileChunk { file, data, .. } }) => {
                Some((*id, *file, data.len()))
            }
            _ => None,
        };
        if let Some((id, upload, bytes)) = piece {
            self.bulk.push_back(Piece { id, upload, bytes, message });
            return Ok(());
        }
        // The pieces of a cancelled upload that have not gone do not go:
        // over a slow link they would hold it for seconds, for a file
        // nobody wants. Whoever still waits for their answers is told.
        if let ClientMessage::Request(Request { call: Call::FileCancel { file }, .. }) = &message {
            let (dropped, kept): (VecDeque<Piece>, VecDeque<Piece>) =
                std::mem::take(&mut self.bulk).into_iter().partition(|piece| piece.upload == *file);
            self.bulk = kept;
            for piece in dropped {
                // Taken out before it is called: a slot may call in again.
                let slot = self.pending.lock().remove(&piece.id);
                if let Some(slot) = slot {
                    slot(CallResult::Error(CallError::failed("upload cancelled")));
                }
            }
        }
        framed.send(&message)
    }

    fn a_piece_may_go(&self) -> bool {
        !self.bulk.is_empty() && self.pace.room()
    }

    fn send_a_piece<S: Transport>(&mut self, framed: &mut Framed<S>) -> Result<(), ProtocolError> {
        if !self.pace.room() {
            return Ok(());
        }
        let Some(piece) = self.bulk.pop_front() else { return Ok(()) };
        // Before the write: a write that waits for the socket is the
        // link being full, which is what the pace is there to see.
        self.pace.sent(piece.id, piece.bytes, Instant::now());
        framed.send(&piece.message)?;
        Ok(())
    }
}
