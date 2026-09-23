//! The client half of the wire: a connection, calls that never block the
//! caller, and the stream of everything nobody asked for.
//!
//! One thread owns the socket. It sends what is queued *before* it reads — a
//! keystroke stuck behind an incoming screen is a keystroke the person feels
//! (PR14) — and hands replies and updates to whoever registered for them.
//! Nothing here waits for the daemon on the caller's thread unless the caller
//! asks for exactly that, which only the command line and tests do (PR15).

pub mod connect;
pub mod metered;

use std::{
    collections::HashMap,
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    time::Duration,
};

use futures::channel::oneshot;
use molf_platform::wake::{self, Ready, Waker};
use molf_proto::{
    Call, CallError, CallResult, ClientMessage, ErrorCode, Framed, Input, InputEvent, ProtocolError, Request,
    ServerHello, ServerMessage, SessionId, Update,
};

pub use connect::{Started, connect, connect_or_start};

/// What reaches the owner of the connection without having been asked for.
#[derive(Debug)]
pub enum Event {
    Update(Update),
    /// The connection is over. `intended` means the daemon said it was
    /// stopping on purpose — and then a new one must not be started (PR16).
    Closed { intended: bool },
}

pub type Sink = Box<dyn Fn(Event) + Send>;
type ReplySlot = Box<dyn FnOnce(CallResult) + Send>;

#[derive(Default)]
pub struct Traffic {
    pub sent: AtomicU64,
    pub received: AtomicU64,
    /// Actual socket bytes, including HTTP upgrade and WebSocket framing.
    pub wire_sent: AtomicU64,
    pub wire_received: AtomicU64,
}

pub struct Client {
    pub hello: ServerHello,
    pub traffic: Arc<Traffic>,
    outgoing: Mutex<Sender<ClientMessage>>,
    waker: Arc<Waker>,
    pending: Arc<Mutex<HashMap<u32, ReplySlot>>>,
    next_request: AtomicU32,
    next_input: AtomicU64,
    alive: Arc<AtomicBool>,
    /// Set when the last handle goes away, so the thread — asleep in `poll` —
    /// can be woken to find out and close the socket.
    closing: Arc<AtomicBool>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        self.waker.wake();
    }
}

impl Client {
    /// Takes over a connection whose handshake is done, and starts its thread.
    pub fn start(mut framed: Framed<metered::Metered<UnixStream>>, hello: ServerHello, sink: Sink) -> Result<Arc<Self>, ProtocolError> {
        // Short, so that draining what the socket has buffered ends with a
        // quick "nothing more" rather than a block; the waiting is `poll`'s.
        framed
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(1)))
            .map_err(|e| ProtocolError::Io(e.to_string()))?;
        let fd = framed.get_mut().as_raw_fd();
        let (waker, mut wake_reader) = wake::pair().map_err(|e| ProtocolError::Io(e.to_string()))?;
        let waker = Arc::new(waker);
        let (out_tx, out_rx) = channel::<ClientMessage>();
        let pending: Arc<Mutex<HashMap<u32, ReplySlot>>> = Default::default();
        let alive = Arc::new(AtomicBool::new(true));
        let closing = Arc::new(AtomicBool::new(false));
        let traffic = Arc::new(Traffic::default());

        let thread = Thread {
            pending: pending.clone(),
            alive: alive.clone(),
            closing: closing.clone(),
            traffic: traffic.clone(),
            waker: waker.clone(),
        };
        std::thread::Builder::new()
            .name("daemon-connection".into())
            .spawn(move || {
                let intended = thread.run(&mut framed, fd, &out_rx, &mut wake_reader, &sink);
                thread.alive.store(false, Ordering::Release);
                // Whoever is still waiting for an answer gets one: the outcome
                // of their call is unknown, and that is what they are told —
                // never silence, and never an invitation to retry (PR16).
                for (_, slot) in thread.pending.lock().unwrap().drain() {
                    slot(CallResult::Error(CallError::new(ErrorCode::Unknown).with_message("connection closed")));
                }
                sink(Event::Closed { intended });
            })
            .map_err(|e| ProtocolError::Io(e.to_string()))?;

        Ok(Arc::new(Self {
            hello,
            traffic,
            outgoing: Mutex::new(out_tx),
            waker,
            pending,
            next_request: AtomicU32::new(1),
            next_input: AtomicU64::new(1),
            alive,
            closing,
        }))
    }

    pub fn is_connected(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Whether the daemon named this capability (PR5).
    pub fn can(&self, capability: &str) -> bool {
        self.hello.capabilities.iter().any(|c| c == capability)
    }

    fn enqueue(&self, message: ClientMessage) -> bool {
        let sent = self.is_connected() && self.outgoing.lock().unwrap().send(message).is_ok();
        if sent {
            self.waker.wake();
        }
        sent
    }

    /// A call whose answer is handed to `on_reply`, on the connection's
    /// thread. The building block for the two below.
    pub fn request_with(&self, call: Call, on_reply: impl FnOnce(CallResult) + Send + 'static) {
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        self.pending.lock().unwrap().insert(id, Box::new(on_reply));
        if !self.enqueue(ClientMessage::Request(Request { id, call }))
            && let Some(slot) = self.pending.lock().unwrap().remove(&id)
        {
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
    traffic: Arc<Traffic>,
    waker: Arc<Waker>,
}

impl Thread {
    /// Returns whether the daemon announced that it was stopping on purpose.
    fn run(
        &self,
        framed: &mut Framed<metered::Metered<UnixStream>>,
        fd: i32,
        outgoing: &Receiver<ClientMessage>,
        wake_reader: &mut wake::WakeReader,
        sink: &Sink,
    ) -> bool {
        let mut intended = false;
        loop {
            // Nobody holds the client any more: nobody wants this connection.
            if self.closing.load(Ordering::Acquire) {
                return intended;
            }
            // Outgoing first (PR14).
            loop {
                match outgoing.try_recv() {
                    Ok(message) => {
                        if framed.send(&message).is_err() {
                            return intended;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    // The `Client` was dropped: nobody wants this connection.
                    Err(TryRecvError::Disconnected) => return intended,
                }
            }
            loop {
                match framed.recv::<ServerMessage>() {
                    Ok(Some(ServerMessage::Reply(reply))) => {
                        // A caller that gave up is normal, so a missing slot
                        // is not an error.
                        let slot = self.pending.lock().unwrap().remove(&reply.id);
                        if let Some(slot) = slot {
                            slot(reply.result);
                        }
                    }
                    Ok(Some(ServerMessage::Update(update))) => {
                        if matches!(update, Update::ShuttingDown) {
                            intended = true;
                        }
                        sink(Event::Update(update));
                    }
                    Ok(Some(_)) | Ok(None) => {}
                    Err(ProtocolError::WouldBlock) => break,
                    Err(_) => return intended,
                }
                // A keystroke typed while a burst of screens is being read
                // does not wait for the burst to end.
                if let Ok(message) = outgoing.try_recv()
                    && framed.send(&message).is_err()
                {
                    return intended;
                }
            }
            self.traffic.sent.store(framed.sent, Ordering::Relaxed);
            self.traffic.received.store(framed.received, Ordering::Relaxed);
            self.traffic.wire_sent.store(framed.get_mut().sent(), Ordering::Relaxed);
            self.traffic.wire_received.store(framed.get_mut().received(), Ordering::Relaxed);
            match wake_reader.wait(fd, &self.waker, None) {
                Ok(Ready::Socket | Ready::Woken | Ready::Timeout) => {}
                Err(_) => return intended,
            }
        }
    }
}
