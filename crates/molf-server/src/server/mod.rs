//! Accepting clients and serving them (PR).
//!
//! One thread per connection, blocked in `poll` on the socket and on a wake-up
//! pipe: it reads what the client says, and writes whatever anybody has put in
//! its outbox — replies, the list, agents — and the screens of the sessions it
//! is attached to. A slow client holds up only its own thread; the
//! screens it missed collapse into the newest one, because a tracker diffs
//! against what was last *sent*, not against what was last produced (PR10).

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_platform::wake::{self, Ready, WakeReader};
use molf_proto::{
    CallError, CallResult, ClientMessage, Framed, ProtocolError, Recv, RefusedReason, Role, ScreenDelta, ServerHello,
    ServerMessage, SessionId, Theme, Transport, Update,
};

use crate::{entry::Entry, hub::Hub, net::Peer, registry::Outbox, tracker::ScreenTracker};

mod calls;
mod conversations;
mod gate;
mod git;
mod input;
mod integrations;
mod screen;
mod socket;
mod submit;
mod upload;
mod voice;
mod worktrees;

use gate::{Gate, gate};
use socket::handshake;
pub use socket::listen;
pub(crate) use voice::{whisper_outdated, whisper_settle};

/// Screens an attachment may have sent and not yet had acknowledged (D144,
/// D288). One was the first rule: across 200 ms of ping that is five
/// pictures a second, and an agent's TUI redrawing as a person types lags a
/// whole round trip behind every key. Four keep a link that far away busy
/// and still let nothing pile up: the fifth waits, and is then the newest.
/// Each is a delta against the one before it, which the connection
/// delivers in order, so the client applies them as they come.
const SCREENS_IN_FLIGHT: usize = 4;

/// One session watched by one client, at the pace that client asked for.
struct Attachment {
    entry: Arc<Entry>,
    tracker: ScreenTracker,
    interval: Duration,
    last_sent: Instant,
    /// The generations of the screens sent and not yet acknowledged, oldest
    /// first (D144, D288): with [`SCREENS_IN_FLIGHT`] of them out, the next
    /// one waits, and then it is the newest.
    unacked: VecDeque<u64>,
    seen_generation: Option<u64>,
    incarnation: u32,
    observer: bool,
    /// This showing's own size (MB3): the pty takes it when this client
    /// types, and gives it back when another one does.
    cols: u16,
    rows: u16,
}

impl Attachment {
    /// What this client has not seen of the published picture, as a delta,
    /// marked as sent. `None` when it has seen it all, or nothing differs.
    fn catch_up(&mut self, session: SessionId, now: Instant) -> Option<ScreenDelta> {
        let published = self.entry.published();
        if self.seen_generation == Some(published.generation) {
            return None;
        }
        if published.incarnation != self.incarnation {
            // Another process draws here now: what the client holds is a
            // picture of the old one and cannot be patched.
            self.tracker.reset();
            self.incarnation = published.incarnation;
        }
        self.seen_generation = Some(published.generation);
        let delta = self.tracker.delta(session, published.incarnation, &published.screen)?;
        self.last_sent = now;
        self.unacked.push_back(delta.generation);
        Some(delta)
    }
}

struct Connection {
    hub: Arc<Hub>,
    client: u64,
    outbox: Outbox,
    attachments: HashMap<SessionId, Attachment>,
    /// Over the network, with a certificate: a paired device, or a guest
    /// that may only `Pair` (MB4). `None` is the unix socket.
    peer: Option<Peer>,
    /// A guest's time to send `Pair`.
    guest_deadline: Option<Instant>,
    /// This client's theme (T11), once it has said: what a program in a
    /// session it types into is told its colours are.
    theme: Option<Theme>,
    /// The repositories this client watches (`GitWatch`, D300): their
    /// thread ends with the connection.
    git_watch: crate::git::watch::Watch,
    /// Files this client began to upload and has not finished (D364), by
    /// its own numbers: removed with the connection.
    uploads: HashMap<u64, crate::uploads::Partial>,
}

/// How a connection ended, and as whom: a guest that paired ends as a
/// device.
pub struct Served {
    pub ended: Result<(), ProtocolError>,
    pub peer: Option<Peer>,
}

/// What a connection needs before its first byte is read: its number among
/// the clients, and the outbox anybody may queue for it.
struct Opened {
    client: u64,
    outbox: Outbox,
    receiver: Receiver<ServerMessage>,
    wake_reader: WakeReader,
}

/// Counted as a client from here on. `None` once the daemon is leaving:
/// the connection closes unanswered, and its client starts the next
/// daemon as after any other lost connection.
fn open(hub: &Hub, peer: Option<Peer>) -> std::io::Result<Option<Opened>> {
    let (waker, wake_reader) = wake::pair()?;
    let (sender, receiver) = channel::<ServerMessage>();
    let outbox = Outbox::new(sender, Arc::new(waker));
    Ok(hub.add_client(outbox.clone(), peer).map(|client| Opened { client, outbox, receiver, wake_reader }))
}

/// A connection from its WebSocket handshake to its end, over whatever it
/// runs on — the unix socket, or TLS that `net::accept` has admitted.
/// `shaken` is called once the handshake is done: what bounds it is the
/// caller's.
pub fn serve<S: Transport>(stream: S, hub: Arc<Hub>, peer: Option<Peer>, shaken: impl FnOnce()) -> Served {
    match open(&hub, peer) {
        Ok(Some(opened)) => serve_opened(stream, hub, opened, peer, shaken),
        Ok(None) => Served { ended: Err(ProtocolError::Closed), peer },
        Err(error) => Served { ended: Err(error.into()), peer },
    }
}

fn serve_opened<S: Transport>(
    stream: S,
    hub: Arc<Hub>,
    opened: Opened,
    peer: Option<Peer>,
    shaken: impl FnOnce(),
) -> Served {
    let Opened { client, outbox, receiver, wake_reader } = opened;
    let mut connection = Connection {
        hub: hub.clone(),
        client,
        outbox,
        attachments: HashMap::new(),
        peer,
        guest_deadline: matches!(peer, Some(Peer::Guest(_))).then(|| Instant::now() + hub.timing.guest_wait),
        theme: None,
        git_watch: Default::default(),
        uploads: HashMap::new(),
    };
    let ended = handshake(stream).and_then(|framed| {
        shaken();
        connection.run(framed, receiver, wake_reader)
    });
    for (_, attachment) in connection.attachments.drain() {
        attachment.entry.remove_watcher(client);
    }
    hub.remove_client(client);
    Served { ended, peer: connection.peer }
}

impl Connection {
    /// The loop, over whatever the connection runs on.
    fn run<S: Transport>(
        &mut self,
        mut framed: Framed<S>,
        receiver: Receiver<ServerMessage>,
        mut wake_reader: WakeReader,
    ) -> Result<(), ProtocolError> {
        // The waiting is `poll`'s; reads only take what is there (try_recv).
        framed.set_read_timeout(None)?;
        let fd = framed.raw_socket();
        let waker = self.outbox.waker();

        framed.send(&ServerMessage::Hello(ServerHello {
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            run: self.hub.run.clone(),
            uptime_secs: self.hub.started.elapsed().as_secs(),
            machine: self.hub.machine(),
        }))?;
        loop {
            // A revoked phone, or the network switched off (MB4, MB5): the
            // connection ends here, whatever is queued for it.
            if self.outbox.is_closing() {
                framed.close();
                return Err(ProtocolError::Closed);
            }
            // Everything the socket has for us.
            loop {
                match framed.try_recv::<ClientMessage>() {
                    Ok(Recv::Message(message)) => {
                        if let Err(error) = self.handle(message) {
                            // The answer that says why goes out before the
                            // door closes: a guest learns that its secret
                            // was wrong, not that the network dropped.
                            while let Ok(message) = receiver.try_recv() {
                                let _ = framed.send(&message);
                                self.outbox.delivered();
                            }
                            framed.close();
                            return Err(error);
                        }
                    }
                    Ok(Recv::Idle) => break,
                    // A frame that does not decode is refused, and the
                    // connection with it (PR6): nothing after it can be
                    // trusted to mean what it says.
                    Err(error) => return Err(error),
                }
            }
            // Replies and updates queued by anybody, in the order queued.
            while let Ok(message) = receiver.try_recv() {
                framed.send(&message)?;
                self.outbox.delivered();
            }
            let mut next_due = self.push_screens(&mut framed)?;
            if let Some(deadline) = self.guest_deadline {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    framed.close();
                    return Err(ProtocolError::Handshake("no Pair within the guest's time".into()));
                }
                next_due = Some(next_due.map_or(left, |d| d.min(left)));
            }
            match wake_reader.wait(fd, &waker, next_due)? {
                Ready::Socket | Ready::Woken | Ready::Timeout => {}
            }
        }
    }

    /// Screens that moved since this connection last sent one, no faster than
    /// the client asked. Returns how long until a held-back screen is due.
    fn push_screens<S: Transport>(&mut self, framed: &mut Framed<S>) -> Result<Option<Duration>, ProtocolError> {
        let now = Instant::now();
        let mut next_due: Option<Duration> = None;
        for (id, attachment) in self.attachments.iter_mut() {
            if attachment.seen_generation == Some(attachment.entry.generation()) {
                continue;
            }
            // Enough screens are on their way: an ack wakes this loop.
            if attachment.unacked.len() >= SCREENS_IN_FLIGHT {
                continue;
            }
            let since = now.duration_since(attachment.last_sent);
            if since < attachment.interval {
                let wait = attachment.interval - since;
                next_due = Some(next_due.map_or(wait, |d| d.min(wait)));
                continue;
            }
            if let Some(delta) = attachment.catch_up(*id, now) {
                framed.send(&ServerMessage::Update(Update::Screen { delta }))?;
            }
        }
        Ok(next_due)
    }

    /// An error ends the connection: a guest that does anything but `Pair`
    /// (MB4), or a frame nobody should have sent.
    fn handle(&mut self, message: ClientMessage) -> Result<(), ProtocolError> {
        match gate(self.peer, &message) {
            Gate::Pass => {}
            Gate::Close(why) => return Err(ProtocolError::Handshake(why.into())),
            Gate::Pair(fingerprint) => {
                let ClientMessage::Request(request) = message else { unreachable!("gate pairs requests only") };
                return self.pair(request.id, fingerprint, request.call);
            }
            Gate::Refuse => {
                let ClientMessage::Request(request) = message else { unreachable!("gate refuses requests only") };
                self.outbox.reply(request.id, CallResult::Error(CallError::refused(RefusedReason::LocalOnly)));
                return Ok(());
            }
        }
        match message {
            ClientMessage::Hello(hello) => match (self.peer, hello.role) {
                // Over the network the listener has decided already: a phone
                // or a guest, whatever the hello says (D206, D234).
                (Some(_), _) => {}
                (None, Role::Watcher) => self.hub.client_watches(self.client),
                (None, Role::WindowAfar | Role::Phone) => self.hub.client_is_window_afar(self.client),
                // This machine's window: where it draws is where new
                // sessions start (D208).
                (None, Role::Window { desktop }) => {
                    if let Some(desktop) = desktop {
                        self.hub.launcher().set_desktop(desktop);
                    }
                }
            },
            ClientMessage::Input { input } => self.input(input),
            // An ack covers every screen up to its generation: a client
            // that acknowledges only the last of several frees them all.
            ClientMessage::Ack { session, generation } => {
                if let Some(attachment) = self.attachments.get_mut(&session) {
                    while attachment.unacked.front().is_some_and(|sent| *sent <= generation) {
                        attachment.unacked.pop_front();
                    }
                }
            }
            ClientMessage::Request(request) => {
                if let Some(result) = self.call(request.id, request.call) {
                    self.outbox.reply(request.id, result);
                }
            }
        }
        Ok(())
    }
}
