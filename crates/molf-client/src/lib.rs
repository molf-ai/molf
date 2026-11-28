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
pub mod images;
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
    ServerHello, ServerMessage, SessionId, Stream, Transport, Update,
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

/// What a holder of the client hands the connection's thread.
enum Outgoing {
    /// A message for the daemon.
    Say(ClientMessage),
    /// The pieces of this stream not yet sent are not to be (`Client::void`):
    /// a word for the thread alone, the daemon hears nothing of it.
    Void(Stream),
}

pub struct Client {
    pub hello: ServerHello,
    outgoing: Sender<Outgoing>,
    waker: Arc<Waker>,
    pending: Arc<Mutex<HashMap<u32, ReplySlot>>>,
    next_request: AtomicU32,
    typist: Arc<Typist>,
    /// This connection's number among the typist's.
    connection: u64,
    /// Set by `typing_here`, taken by the thread.
    typing_here: Arc<AtomicBool>,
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
        let (out_tx, out_rx) = channel::<Outgoing>();
        // Who types is said to the daemon, and what the last connection
        // did not deliver goes, once this one is taken for the typist's
        // own (`typing_here`).
        let connection = typist.begin();
        let typing_here = Arc::new(AtomicBool::new(false));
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
            connection,
            run: hello.run.clone(),
            typing_here: typing_here.clone(),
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
            connection,
            typing_here,
            alive,
            closing,
            ended: Mutex::new(ended),
        }))
    }

    pub fn is_connected(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn enqueue(&self, message: ClientMessage) -> bool {
        self.hand(Outgoing::Say(message))
    }

    fn hand(&self, outgoing: Outgoing) -> bool {
        let sent = self.is_connected() && self.outgoing.send(outgoing).is_ok();
        if sent {
            self.waker.wake();
        }
        sent
    }

    /// Nobody wants `stream` any more: its pieces that have not gone to
    /// the daemon are dropped, and whoever waits for their answers is
    /// answered "not sent". For a stream that ends without a call of its
    /// own — the requests for a picture no screen shows any longer (D363);
    /// an upload is ended by `Call::FileCancel`, which does this by
    /// itself. Pieces already on the wire are answered as ever.
    pub fn void(&self, stream: Stream) {
        self.hand(Outgoing::Void(stream));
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

    /// This is the connection its holder speaks through — the one a
    /// window's link took for its own, not a try that finished after it
    /// was given up on: what the typist kept of the last one goes through
    /// here, and what it lets go is said here (D361). Said by whoever
    /// starts the client, once it has decided to keep it and before it
    /// attaches to anything. A client nobody says this of types and sends
    /// nothing again.
    pub fn typing_here(&self) {
        self.typing_here.store(true, Ordering::Release);
        self.waker.wake();
    }

    /// Input for a session. Returns the id a rejection would name (PR12).
    /// On a connection already gone it is still the typist's: kept for the
    /// next one, if a person types here (D361).
    pub fn input(&self, session: SessionId, incarnation: u32, event: InputEvent) -> u64 {
        self.typist.typed(self.connection, session, incarnation, event, Instant::now(), |input| {
            self.enqueue(ClientMessage::Input { input })
        })
    }
}

struct Thread {
    pending: Arc<Mutex<HashMap<u32, ReplySlot>>>,
    alive: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
    waker: Arc<Waker>,
    typist: Arc<Typist>,
    /// This connection's number among the typist's.
    connection: u64,
    /// The start of the daemon it is to.
    run: String,
    /// Its holder took it for the one it speaks through (`typing_here`).
    typing_here: Arc<AtomicBool>,
}

/// What the thread keeps of a connection besides its socket.
struct Serving {
    sender: send::Sender,
    /// The last input sent again for each session, and whether a refusal
    /// of it was already told: one says it for all.
    sent_again: HashMap<SessionId, (u64, bool)>,
    /// The person was told on this connection that something typed was
    /// not sent again: once says it, however many sessions it was typed
    /// into.
    told_lost: bool,
}

impl Thread {
    /// Returns whether the daemon announced that it was stopping on purpose.
    fn run<S: Transport>(
        &self,
        framed: &mut Framed<S>,
        fd: molf_proto::RawSocket,
        outgoing: &Receiver<Outgoing>,
        wake_reader: &mut wake::WakeReader,
        sink: &Sink,
    ) -> bool {
        let mut intended = false;
        let mut serving = Serving {
            sender: send::Sender::new(PATIENCE, Instant::now()),
            sent_again: HashMap::new(),
            told_lost: false,
        };
        let ended = self.serve(framed, fd, outgoing, wake_reader, sink, &mut serving, &mut intended);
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
    ///
    /// Whether the link under it is still there is not asked here. A link
    /// that died is seen where bytes are acknowledged — by TCP, told to
    /// give up in a quarter of a minute (`notice_a_dead_link`), and by
    /// `ssh`, which asks its server every few seconds (`reach::Ssh`) — and
    /// reaches this loop as a read or a write that fails (D362). From
    /// here it cannot be seen: a question to the daemon waits behind
    /// whatever is being sent, and silence while a megabyte crosses a slow
    /// link is the same silence as a dead one's.
    #[allow(clippy::too_many_arguments)]
    fn serve<S: Transport>(
        &self,
        framed: &mut Framed<S>,
        fd: molf_proto::RawSocket,
        outgoing: &Receiver<Outgoing>,
        wake_reader: &mut wake::WakeReader,
        sink: &Sink,
        serving: &mut Serving,
        intended: &mut bool,
    ) -> Result<(), ProtocolError> {
        loop {
            // Nobody holds the client any more: nobody wants this connection.
            if self.closing.load(Ordering::Acquire) {
                framed.close();
                return Ok(());
            }
            self.accepted(serving, framed, sink)?;
            // Outgoing first (PR14).
            loop {
                match outgoing.try_recv() {
                    Ok(handed) => {
                        self.take(serving, framed, handed, sink)?;
                        // Out as it is queued while the socket has room:
                        // the first of many does not wait for the last to
                        // be encoded.
                        if !serving.sender.blocked() {
                            self.pump(&mut serving.sender, framed)?;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    // The `Client` was dropped: nobody wants this connection.
                    Err(TryRecvError::Disconnected) => return Ok(()),
                }
            }
            self.pump(&mut serving.sender, framed)?;
            loop {
                match framed.recv::<ServerMessage>()? {
                    Recv::Message(ServerMessage::Reply(reply)) => {
                        serving.sender.answered(reply.id, Instant::now());
                        // A caller that gave up is normal, so a missing slot
                        // is not an error.
                        let slot = self.pending.lock().remove(&reply.id);
                        if let Some(slot) = slot {
                            slot(reply.result);
                        }
                    }
                    // The typist's, and nobody else's news.
                    Recv::Message(ServerMessage::Update(Update::InputTaken { session, upto })) => {
                        self.typist.taken(session, upto);
                    }
                    Recv::Message(ServerMessage::Update(update)) => {
                        match &update {
                            Update::ShuttingDown => *intended = true,
                            // The daemon waits for this before the next
                            // screen (D144): it is said now, not after
                            // whatever the interface does with the screen,
                            // and its lane takes it past whatever waits to
                            // be sent.
                            Update::Screen { delta } => {
                                let ack = ClientMessage::Ack { session: delta.session, generation: delta.generation };
                                serving.sender.queue(framed, &ack)?;
                            }
                            // Nothing typed into a session that is gone is
                            // kept.
                            Update::SessionRemoved { session } => self.typist.forget(*session),
                            _ => {}
                        }
                        // Input sent again to a program that is gone is
                        // refused key by key; the person is told once.
                        if let Update::InputRejected { input_id, session, .. } = &update
                            && let Some((last, told)) = serving.sent_again.get_mut(session)
                            && *input_id <= *last
                            && std::mem::replace(told, true)
                        {
                            continue;
                        }
                        sink(Event::Update(Box::new(update)));
                    }
                    Recv::Message(ServerMessage::Hello(_)) => {}
                    Recv::Idle => break,
                }
                // A keystroke typed while a burst of screens is being read
                // does not wait for the burst to end, nor does an ack.
                if let Ok(handed) = outgoing.try_recv() {
                    self.take(serving, framed, handed, sink)?;
                }
                self.pump(&mut serving.sender, framed)?;
            }
            // What was read may have made room: an answer for a piece.
            self.pump(&mut serving.sender, framed)?;
            let wait = serving.sender.patience_left(Instant::now());
            let io = wake_reader.wait_io(fd, serving.sender.blocked(), &self.waker, wait)?;
            if io.writable {
                serving.sender.writable(Instant::now());
            }
        }
    }

    /// The holder took this connection for its own since the last look:
    /// the daemon is told who types on it — which makes it, for the
    /// daemon too, the one this typist speaks through — the typist is
    /// told, and the person of what it lets go: another start of the
    /// daemon, or input grown old. Looked at before anything is said to
    /// the daemon, so that the first attaching already sends again.
    fn accepted<S: Transport>(
        &self,
        serving: &mut Serving,
        framed: &mut Framed<S>,
        sink: &Sink,
    ) -> Result<(), ProtocolError> {
        if !self.typing_here.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let Some(typist) = self.typist.id() else { return Ok(()) };
        serving.sender.queue(framed, &ClientMessage::Typing { typist })?;
        if let Some(lost) = self.typist.accept(self.connection, &self.run, Instant::now()).first() {
            self.tell_lost(serving, *lost, sink);
        }
        Ok(())
    }

    /// What the person is told when what they typed into a connection
    /// that broke is not sent with the next: once a connection.
    fn tell_lost(&self, serving: &mut Serving, lost: typist::Lost, sink: &Sink) {
        if std::mem::replace(&mut serving.told_lost, true) {
            return;
        }
        sink(Event::Update(Box::new(Update::InputRejected {
            input_id: lost.input_id,
            session: lost.session,
            incarnation: lost.incarnation,
            error: CallError::refused(molf_proto::RefusedReason::Lost),
        })));
    }

    /// What a holder of the client handed over: a message to say, or a
    /// stream to stop sending the pieces of — whose callers hear of it
    /// with the next pump.
    fn take<S: Transport>(
        &self,
        serving: &mut Serving,
        framed: &mut Framed<S>,
        handed: Outgoing,
        sink: &Sink,
    ) -> Result<(), ProtocolError> {
        match handed {
            Outgoing::Say(message) => self.say(serving, framed, message, sink),
            Outgoing::Void(stream) => {
                serving.sender.void(stream);
                Ok(())
            }
        }
    }

    /// A message from whoever holds the client, into the sender — and with
    /// it what was typed on the last connection for the same session: right
    /// after the session is attached, so that it lands as typing does, at
    /// that showing's size and with its rights; or right before the first
    /// thing typed there now, if that comes before any attaching.
    fn say<S: Transport>(
        &self,
        serving: &mut Serving,
        framed: &mut Framed<S>,
        message: ClientMessage,
        sink: &Sink,
    ) -> Result<(), ProtocolError> {
        self.accepted(serving, framed, sink)?;
        // A focus or a pointer passing over is no typing: it brings
        // nothing ahead of the session's attaching.
        if let ClientMessage::Input { input } = &message
            && input.event().typed()
        {
            self.send_again(serving, framed, input.session(), Some(input.input_id()), sink)?;
        }
        if !serving.sender.queue(framed, &message)? {
            // Larger than a message may be: it was not sent, and whoever
            // said it hears so in the words the daemon would have used.
            match message {
                ClientMessage::Input { input } => {
                    self.typist.refused(input.session(), input.input_id());
                    sink(Event::Update(Box::new(Update::InputRejected {
                        input_id: input.input_id(),
                        session: input.session(),
                        incarnation: input.incarnation(),
                        error: CallError::new(ErrorCode::TooLarge),
                    })));
                }
                ClientMessage::Request(request) => {
                    let slot = self.pending.lock().remove(&request.id);
                    if let Some(slot) = slot {
                        slot(CallResult::Error(CallError::new(ErrorCode::TooLarge)));
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        if let ClientMessage::Request(Request { call: Call::Attach { session, .. }, .. }) = &message {
            self.send_again(serving, framed, *session, None, sink)?;
        }
        Ok(())
    }

    /// What the last connection did not deliver to `session`, now that
    /// this one speaks to it: sent again, or let go and said so.
    fn send_again<S: Transport>(
        &self,
        serving: &mut Serving,
        framed: &mut Framed<S>,
        session: SessionId,
        before: Option<u64>,
        sink: &Sink,
    ) -> Result<(), ProtocolError> {
        let inputs = match self.typist.again(self.connection, session, before, Instant::now()) {
            typist::Again::Nothing => return Ok(()),
            typist::Again::Lost(lost) => {
                self.tell_lost(serving, lost, sink);
                return Ok(());
            }
            typist::Again::Send(inputs) => inputs,
        };
        for input in inputs {
            // It fitted the wire once; what the wire refuses now is let go.
            let id = input.input_id();
            if serving.sender.queue(framed, &ClientMessage::Input { input })? {
                serving.sent_again.insert(session, (id, false));
            } else {
                self.typist.refused(session, id);
            }
        }
        Ok(())
    }

    /// Writes what the socket takes, and tells whoever waited for the
    /// answers to pieces that were dropped unsent.
    fn pump<S: Transport>(&self, sender: &mut send::Sender, framed: &mut Framed<S>) -> Result<(), ProtocolError> {
        sender.pump(framed, Instant::now())?;
        for id in sender.take_voided() {
            // Taken out before it is called: a slot may call in again.
            let slot = self.pending.lock().remove(&id);
            if let Some(slot) = slot {
                slot(CallResult::Error(CallError::failed("not sent: nobody wants it any more")));
            }
        }
        Ok(())
    }
}
