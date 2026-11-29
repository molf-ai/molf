//! Accepting clients and serving them (PR).
//!
//! One thread per connection, waiting in `poll` on the socket and on a
//! wake-up pipe: it reads what the client says, and sends whatever anybody
//! has put in its outbox — replies, the list, agents — and the screens of
//! the sessions it is attached to. It sends through `molf_proto::send`, the
//! same rule as the client's side (D360): it never waits in a write, so it
//! reads on while a slow client's socket is full, and a client that takes
//! nothing for too long loses its connection instead of holding this
//! thread. A slow client holds up only its own thread; the screens it
//! missed collapse into the newest one, because a tracker diffs against
//! what was last *sent*, not against what was last produced (PR3).

use std::{
    collections::HashMap,
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_platform::wake::{self, WakeReader};
use molf_proto::{
    CallError, CallResult, ClientMessage, ErrorCode, Framed, ProtocolError, Recv, RefusedReason, Reply, Role,
    ScreenDelta, ServerHello, ServerMessage, SessionId, SessionMeta, Theme, Transport, Update, send::Sender,
};

use crate::{entry::Entry, hub::Hub, net::Peer, registry::Outbox, tracker::ScreenTracker};

mod calls;
mod files;
mod gate;
mod input;
mod pictures;
mod screen;
mod socket;
mod voice;

use gate::{Gate, gate};
use socket::handshake;
pub use socket::listen;

/// One session watched by one client, at the pace that client asked for.
struct Attachment {
    entry: Arc<Entry>,
    tracker: ScreenTracker,
    interval: Duration,
    last_sent: Instant,
    /// The screen sent and not yet acknowledged (D144): until it is, the
    /// next one waits, and then it is the newest.
    awaiting: Option<u64>,
    seen_generation: Option<u64>,
    incarnation: u32,
    observer: bool,
    /// What this showing asked to be, its cell with it if it named one
    /// (MB3, D363): the pty takes it when this client types, and gives it
    /// back when another one does.
    showing: screen::Showing,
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
        self.awaiting = Some(delta.generation);
        Some(delta)
    }

    /// The next screen sent to this showing says which pictures there
    /// are, changed or not, and is made even if nothing else moved.
    fn owe_pictures(&mut self) {
        self.tracker.owe_images();
        self.seen_generation = None;
    }

    /// The screen `catch_up` made was not sent — larger than a message
    /// may be, which the bounds on a showing's size are there to rule out
    /// (`screen::sane_size`). No ack will come for it: the showing waits
    /// for none, and its next screen is a whole one. The one place that
    /// says so, whichever way the screen was going.
    fn not_sent(&mut self) {
        self.awaiting = None;
        self.tracker.reset();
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
    /// A client of the unix socket that said in its hello it is on another
    /// machine (D206): its pictures go as PNG (D363).
    afar: bool,
    /// A guest's time to send `Pair`.
    guest_deadline: Option<Instant>,
    /// This client's theme (T11), once it has said: what a program in a
    /// session it types into is told its colours are.
    theme: Option<Theme>,
    /// Files and recordings this client is sending (D315, D359), by
    /// number. An upload is the connection's: when it ends, what came of
    /// an unfinished one goes.
    uploads: HashMap<u64, files::Incoming>,
    /// The calls about pictures not yet answered, and the session each is
    /// about: an answer may come from another thread, by its number alone
    /// (`pictures`).
    picture_calls: HashMap<u32, SessionId>,
    /// Who types on this connection, if it said (D361): input is taken
    /// once per typist, whatever connection it comes on.
    /// How this connection's messages are written: what an attaching
    /// measures its first screen in.
    encoding: molf_proto::Encoding,
    typist: Option<Arc<crate::hub::Taken>>,
    /// The typist's input was taken up to here, session by session, since
    /// it was last told.
    taken: HashMap<SessionId, u64>,
    /// Titles and bells not yet sent (PR6): what came one after another,
    /// merged — the latest title of a session, whether its bell rang — and
    /// sent at a pace ([`META_PACE`]), so that a program that changes its
    /// title a thousand times a second sends twenty, not a queue that a
    /// slow link never gets to the end of.
    metas: Vec<SessionMeta>,
    metas_sent: Instant,
}

/// How often titles and bells go to a client. By time, not by whether the
/// socket has room: through `ssh` the socket has room for megabytes the
/// link has not carried (D359), and a title is a state as a screen is —
/// only the latest matters. Twenty a second is more than anybody reads.
const META_PACE: Duration = Duration::from_millis(50);

/// How long a connection being ended waits for the socket to take the
/// answer that says why.
const LAST_WORDS: Duration = Duration::from_secs(1);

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
        afar: false,
        guest_deadline: matches!(peer, Some(Peer::Guest(_))).then(|| Instant::now() + hub.timing.guest_wait),
        theme: None,
        uploads: HashMap::new(),
        picture_calls: HashMap::new(),
        // Until the handshake has said.
        encoding: molf_proto::Encoding::MessagePack,
        typist: None,
        taken: HashMap::new(),
        metas: Vec::new(),
        metas_sent: Instant::now(),
    };
    let ended = handshake(stream).and_then(|framed| {
        shaken();
        connection.run(framed, receiver, wake_reader)
    });
    for (_, attachment) in connection.attachments.drain() {
        attachment.entry.remove_watcher(client);
    }
    connection.pictures_abandoned();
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
        let fd = framed.raw_socket();
        let waker = self.outbox.waker();
        self.encoding = framed.encoding();

        // The hello still under the handshake's bounds, on a socket that
        // blocks; from then on neither a read nor a write waits — the
        // waiting is `poll`'s.
        framed.send(&ServerMessage::Hello(ServerHello {
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            run: self.hub.run.clone(),
            uptime_secs: self.hub.started.elapsed().as_secs(),
            machine: self.hub.machine(),
        }))?;
        framed.set_nonblocking(true)?;
        let mut sender = Sender::new(self.hub.timing.write_patience, Instant::now());
        loop {
            // A revoked phone, or the network switched off (MB4, MB5): the
            // connection ends here, whatever is queued for it.
            if self.outbox.is_closing() {
                framed.close();
                return Err(ProtocolError::Closed);
            }
            // Everything the socket has for us. A frame that does not
            // decode is refused, and the connection with it: nothing after
            // it can be trusted to mean what it says.
            while let Recv::Message(message) = framed.recv::<ClientMessage>()? {
                if let Err(error) = self.handle(message) {
                    // The answer that says why goes out before the door
                    // closes: a guest learns that its secret was wrong, not
                    // that the network dropped.
                    while let Ok(message) = receiver.try_recv() {
                        let _ = sender.queue(&framed, &message);
                    }
                    let _ = sender.finish(&mut framed, LAST_WORDS);
                    framed.close();
                    return Err(error);
                }
            }
            // Once for all the input that came together (D361).
            for (session, upto) in self.taken.drain() {
                sender.queue(&framed, &ServerMessage::Update(Update::InputTaken { session, upto }))?;
                self.outbox.counted();
            }
            // Room made since the last turn is known before anything is
            // decided by it.
            self.pump(&mut sender, &mut framed)?;
            // Replies and updates queued by anybody, in the order queued.
            // Each goes out as it is queued while the socket has room: the
            // first of many is not kept until the last is encoded.
            while let Ok(message) = receiver.try_recv() {
                match message {
                    // A title or a bell waits here for its turn, merged
                    // with the next of its session.
                    ServerMessage::Update(Update::Meta(meta)) => self.keep_meta(meta),
                    message => {
                        // The client stops waiting for a picture it is
                        // told is gone — and its idea of the screen may
                        // be a frame older than the one that was asked:
                        // its showing of that session is owed the
                        // pictures anew, after this answer (D363). Only
                        // that one: another session's set says nothing
                        // of this picture.
                        if let ServerMessage::Reply(reply) = &message
                            && let Some(session) = self.picture_calls.remove(&reply.id)
                            && matches!(reply.result, CallResult::ImageGone)
                            && let Some(attachment) = self.attachments.get_mut(&session)
                        {
                            attachment.owe_pictures();
                        }
                        // In its place among the rest: whatever comes
                        // after a title was said after it.
                        self.send_metas(&mut sender, &framed)?;
                        self.say(&mut sender, &framed, message)?;
                    }
                }
                if !sender.blocked() {
                    self.pump(&mut sender, &mut framed)?;
                }
            }
            let mut next_due = None;
            if !self.metas.is_empty() {
                let since = self.metas_sent.elapsed();
                if since >= META_PACE {
                    self.send_metas(&mut sender, &framed)?;
                } else {
                    next_due = Some(META_PACE - since);
                }
            }
            self.pump(&mut sender, &mut framed)?;
            // A screen is made only for a socket with room for it: for one
            // that is full it would be an old screen by the time it went,
            // and the pass that finds room makes the newest. Nothing is
            // written between this look and the wait unless a screen was
            // made — a write that emptied the queue just after screens
            // were passed over would leave them unsent with nobody to
            // wake this thread.
            if sender.clear() {
                let screens = self.push_screens(&framed, &mut sender)?;
                next_due = match (next_due, screens) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                self.pump(&mut sender, &mut framed)?;
            }
            let now = Instant::now();
            if let Some(deadline) = self.guest_deadline {
                let left = deadline.saturating_duration_since(now);
                if left.is_zero() {
                    framed.close();
                    return Err(ProtocolError::Handshake("no Pair within the guest's time".into()));
                }
                next_due = Some(next_due.map_or(left, |d| d.min(left)));
            }
            if let Some(left) = sender.patience_left(now) {
                next_due = Some(next_due.map_or(left, |d| d.min(left)));
            }
            if wake_reader.wait_io(fd, sender.blocked(), &waker, next_due)?.writable {
                sender.writable(Instant::now());
            }
        }
    }

    /// One of the outbox's messages, into the sender. One larger than a
    /// message may be is not sent — the client's WebSocket would end the
    /// connection over it: an answer is replaced by the refusal, anything
    /// else is dropped and said in the log.
    fn say<S: Transport>(
        &mut self,
        sender: &mut Sender,
        framed: &Framed<S>,
        message: ServerMessage,
    ) -> Result<(), ProtocolError> {
        if sender.queue(framed, &message)? {
            return Ok(());
        }
        match message {
            ServerMessage::Reply(reply) => {
                let refusal = CallResult::Error(CallError::new(ErrorCode::TooLarge));
                sender.queue(framed, &ServerMessage::Reply(Reply { id: reply.id, result: refusal }))?;
            }
            other => {
                tracing::warn!(client = self.client, "a message too large to send was dropped");
                self.outbox.delivered(1);
                // A screen on its way before an answer (a search): its
                // showing must not wait for an ack of it.
                if let ServerMessage::Update(Update::Screen { delta }) = other
                    && let Some(attachment) = self.attachments.get_mut(&delta.session)
                {
                    attachment.not_sent();
                }
            }
        }
        Ok(())
    }

    /// A title or a bell: merged into what waits of its session and
    /// incarnation.
    fn keep_meta(&mut self, meta: SessionMeta) {
        let same =
            self.metas.iter_mut().find(|kept| kept.session == meta.session && kept.incarnation == meta.incarnation);
        match same {
            Some(kept) => {
                kept.bell |= meta.bell;
                if meta.title.is_some() {
                    kept.title = meta.title;
                }
                // One message where there were two.
                self.outbox.delivered(1);
            }
            None => self.metas.push(meta),
        }
    }

    fn send_metas<S: Transport>(&mut self, sender: &mut Sender, framed: &Framed<S>) -> Result<(), ProtocolError> {
        if !self.metas.is_empty() {
            self.metas_sent = Instant::now();
        }
        for meta in std::mem::take(&mut self.metas) {
            self.say(sender, framed, ServerMessage::Update(Update::Meta(meta)))?;
        }
        Ok(())
    }

    /// Writes what the socket takes, and counts what went.
    fn pump<S: Transport>(&self, sender: &mut Sender, framed: &mut Framed<S>) -> Result<(), ProtocolError> {
        let pumped = sender.pump(framed, Instant::now());
        self.outbox.delivered(sender.take_written());
        pumped
    }

    /// Screens that moved since this connection last sent one, no faster than
    /// the client asked. Returns how long until a held-back screen is due.
    fn push_screens<S: Transport>(
        &mut self,
        framed: &Framed<S>,
        sender: &mut Sender,
    ) -> Result<Option<Duration>, ProtocolError> {
        let now = Instant::now();
        let mut next_due: Option<Duration> = None;
        for (id, attachment) in self.attachments.iter_mut() {
            if attachment.seen_generation == Some(attachment.entry.generation()) {
                continue;
            }
            // The last screen has not arrived yet: the ack wakes this loop.
            if attachment.awaiting.is_some() {
                continue;
            }
            let since = now.duration_since(attachment.last_sent);
            if since < attachment.interval {
                let wait = attachment.interval - since;
                next_due = Some(next_due.map_or(wait, |d| d.min(wait)));
                continue;
            }
            if let Some(delta) = attachment.catch_up(*id, now) {
                if sender.queue(framed, &ServerMessage::Update(Update::Screen { delta }))? {
                    self.outbox.counted();
                } else {
                    tracing::warn!(session = id.0, "a screen too large to send was dropped");
                    attachment.not_sent();
                }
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
                (None, Role::WindowAfar | Role::Phone) => {
                    self.afar = true;
                    self.hub.client_is_window_afar(self.client);
                }
                // This machine's window: where it draws is where new
                // sessions start (D208).
                (None, Role::Window { desktop }) => {
                    if let Some(desktop) = desktop {
                        self.hub.launcher().set_desktop(self.client, desktop);
                    }
                }
            },
            ClientMessage::Input { input } => self.input(input),
            // Said once: a connection has one typist, and a client that
            // changed its mind about who it is has only confused itself.
            ClientMessage::Typing { typist } => {
                if self.typist.is_none() {
                    self.typist = Some(self.hub.typist(typist, self.client));
                }
            }
            ClientMessage::Ack { session, generation } => {
                if let Some(attachment) = self.attachments.get_mut(&session)
                    && attachment.awaiting.is_some_and(|awaiting| awaiting <= generation)
                {
                    attachment.awaiting = None;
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
