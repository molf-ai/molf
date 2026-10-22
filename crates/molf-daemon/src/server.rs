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
    os::unix::net::UnixListener,
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_platform::wake::{self, Ready, WakeReader};
use molf_proto::{
    Call, CallError, CallResult, ClientMessage, Encoding, ErrorCode, Framed, Input, InputEvent, ProtocolError, Recv,
    RefusedReason, ScreenDelta, ScreenTracker, SearchMatch, ServerHello, ServerMessage, SessionId, Transport, Update,
    VoiceFailure, WirePath,
};
use molf_session::{InputError, Lost, Mirror};

use crate::{
    convert,
    entry::{Entry, Watcher},
    hub::Hub,
    registry::Outbox,
    remote::Peer,
};

/// How long a new connection may take to finish its handshake. It is counted
/// as a client from the moment it is accepted (see `serve`), and a client
/// keeps the daemon from leaving when idle: a stray connection that never
/// says anything must not keep it alive for ever. Generous next to what a
/// handshake over a local socket takes, which is well under a millisecond
/// (A7: nothing waits without a bound).
const HANDSHAKE_WAIT: Duration = Duration::from_secs(2);

/// How long an unknown certificate has to send `Pair` once the handshake
/// is done; anything else, or silence, ends the connection (MB4).
const GUEST_WAIT: Duration = Duration::from_secs(10);

/// How long `serve` waits after a failed `accept` before the next one.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

const SCREENS_IN_FLIGHT: usize = 4;

/// One session watched by one client, at the pace that client asked for.
struct Attachment {
    entry: Arc<Entry>,
    tracker: ScreenTracker,
    interval: Duration,
    last_sent: Instant,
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

struct Mirroring {
    entry: Arc<Entry>,
    mirror: Arc<Mirror>,
    incarnation: u32,
    observer: bool,
    cols: u16,
    rows: u16,
}

struct Connection {
    hub: Arc<Hub>,
    client: u64,
    outbox: Outbox,
    attachments: HashMap<SessionId, Attachment>,
    mirrors: HashMap<SessionId, Mirroring>,
    /// Over the network, with a certificate: a paired device, or a guest
    /// that may only `Pair` (MB4). `None` is the unix socket.
    remote: Option<Peer>,
    /// A guest's time to send `Pair`.
    guest_deadline: Option<Instant>,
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
fn open(hub: &Hub, remote: Option<Peer>) -> std::io::Result<Option<Opened>> {
    let (waker, wake_reader) = wake::pair()?;
    let (sender, receiver) = channel::<ServerMessage>();
    let outbox = Outbox::new(sender, Arc::new(waker));
    Ok(hub.add_client(outbox.clone(), remote).map(|client| Opened { client, outbox, receiver, wake_reader }))
}

/// A connection from its WebSocket handshake to its end, over whatever it
/// runs on — the unix socket, or TLS that `remote::accept` has admitted.
/// `shaken` is called once the handshake is done: what bounds it is the
/// caller's.
pub fn serve<S: Transport>(stream: S, hub: Arc<Hub>, remote: Option<Peer>, shaken: impl FnOnce()) -> Served {
    match open(&hub, remote) {
        Ok(Some(opened)) => serve_opened(stream, hub, opened, remote, shaken),
        Ok(None) => Served { ended: Err(ProtocolError::Closed), peer: remote },
        Err(error) => Served { ended: Err(error.into()), peer: remote },
    }
}

fn serve_opened<S: Transport>(
    stream: S,
    hub: Arc<Hub>,
    opened: Opened,
    remote: Option<Peer>,
    shaken: impl FnOnce(),
) -> Served {
    let Opened { client, outbox, receiver, wake_reader } = opened;
    let mut connection = Connection {
        hub: hub.clone(),
        client,
        outbox,
        attachments: HashMap::new(),
        mirrors: HashMap::new(),
        remote,
        guest_deadline: matches!(remote, Some(Peer::Guest(_))).then(|| Instant::now() + GUEST_WAIT),
    };
    let ended = handshake(stream).and_then(|framed| {
        shaken();
        connection.run(framed, receiver, wake_reader)
    });
    for (_, attachment) in connection.attachments.drain() {
        attachment.entry.remove_watcher(client);
    }
    hub.remove_client(client);
    Served { ended, peer: connection.remote }
}

/// The unix socket's clients: the window, the command line, the hooks.
pub fn listen(listener: UnixListener, hub: Arc<Hub>) {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(error) => {
                // Out of descriptors, `accept` fails at once and keeps
                // failing; retried without a pause it is a core spinning at
                // full speed until some connection ends.
                tracing::error!("accept failed: {error}");
                std::thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
        };
        // Counted here, before the handshake and before the thread: the idle
        // check counts clients under the same lock, and a connection it did
        // not count could be talking to a daemon that has decided to leave
        // (DM3).
        let opened = match open(&hub, None) {
            Ok(Some(opened)) => opened,
            Ok(None) => continue,
            Err(error) => {
                tracing::error!("connection refused: {error}");
                continue;
            }
        };
        let hub = hub.clone();
        std::thread::Builder::new()
            .name("connection".into())
            .spawn(move || {
                let ended = match stream.set_read_timeout(Some(HANDSHAKE_WAIT)) {
                    Ok(()) => serve_opened(stream, hub, opened, None, || {}).ended,
                    Err(error) => {
                        // Counted in `open`: a client left counted keeps an
                        // idle daemon from leaving (DM3).
                        hub.remove_client(opened.client);
                        Err(error.into())
                    }
                };
                if let Err(error) = ended
                    && !matches!(error, ProtocolError::Closed)
                {
                    // The kind of failure, never what was in the frames (DM3).
                    tracing::warn!("connection ended: {error}");
                }
            })
            .expect("connection thread");
    }
}

fn start_mirror(entry: &Entry, outbox: &Outbox) -> Option<(Arc<Mirror>, u32)> {
    let (session, incarnation) = entry.live_incarnation()?;
    let waker = Arc::downgrade(&outbox.waker());
    let wake = Box::new(move || {
        if let Some(waker) = waker.upgrade() {
            waker.wake();
        }
    });
    match session.mirror(wake) {
        Ok(mirror) => Some((mirror, incarnation)),
        Err(error) => {
            tracing::warn!(session = entry.id.0, "no snapshot to mirror: {error}");
            None
        }
    }
}

/// What a connection may do with one message: the whole of who may do what
/// (MB4, MB5), so that it is read in one place. The unix socket may do
/// anything; a paired phone what `allowed_remotely` lists; a guest may say
/// hello, and its one request is `Pair`.
enum Gate {
    Pass,
    /// The request is refused with `remote`; the connection goes on.
    Refuse,
    /// The request is the guest's pairing attempt, whatever it is.
    Pair(molf_tls::Fingerprint),
    Close(&'static str),
}

fn gate(remote: Option<Peer>, message: &ClientMessage) -> Gate {
    match (remote, message) {
        (None, _) => Gate::Pass,
        (Some(Peer::Guest(_)), ClientMessage::Input { .. }) => Gate::Close("input from an unpaired certificate"),
        (Some(Peer::Guest(fingerprint)), ClientMessage::Request(_)) => Gate::Pair(fingerprint),
        (Some(Peer::Device(_)), ClientMessage::Request(request)) if !allowed_remotely(&request.call) => Gate::Refuse,
        (Some(_), _) => Gate::Pass,
    }
}

/// The phone's list (spec/mobile.md, "Что можно удалённому клиенту"):
/// sessions and what is done in them, and dictation. Not the GUI seat, not
/// the daemon's end, not the palette the window puts into the engine, not
/// pairing and devices — those are the desk's.
fn allowed_remotely(call: &Call) -> bool {
    matches!(
        call,
        Call::ConnectionStats
            | Call::ListSessions
            | Call::SubscribeSessions
            | Call::Spawn(_)
            | Call::RestartSession { .. }
            | Call::Attach { .. }
            | Call::Detach { .. }
            | Call::Resize { .. }
            | Call::Rename { .. }
            | Call::ReorderSession { .. }
            | Call::Kill { .. }
            | Call::MarkSeen { .. }
            | Call::Scroll { .. }
            | Call::ReadSelection { .. }
            | Call::Transcribe { .. }
            | Call::Upload { .. }
            | Call::Report { .. }
            // A known phone that forgot this computer pairs again (D130);
            // with no window open the daemon refuses it like any code.
            | Call::Pair { .. }
    )
}

/// What the speech request could not do, as the protocol says it (V6). The
/// microphone's failures never reach here: the microphone is the window's.
fn voice_error(error: molf_voice::Error) -> CallError {
    use molf_voice::Error;
    match error {
        Error::NoApiKey => CallError::voice(VoiceFailure::NoApiKey),
        Error::TooLong => CallError::voice(VoiceFailure::TooLong),
        Error::Transport(message) => CallError::voice(VoiceFailure::Transport { message }),
        Error::Service { status, message } => CallError::voice(VoiceFailure::Refused { status, message }),
        Error::MicrophoneOpen(message) | Error::MicrophoneLost(message) | Error::Convert(message) => {
            CallError::failed(message)
        }
        Error::NoMicrophone | Error::Silence => CallError::failed("the microphone is the window's"),
    }
}

/// Picks the encoding out of the WebSocket handshake (PR2). A peer speaking a
/// protocol this build cannot read is refused by the handshake itself, before
/// it has sent a message anybody might half-understand.
fn handshake<S: Transport>(stream: S) -> Result<Framed<S>, ProtocolError> {
    use tungstenite::handshake::server::{ErrorResponse, Request, Response};

    let mut chosen = None;
    // The shape is tungstenite's handshake callback, not ours to shrink.
    #[allow(clippy::result_large_err)]
    let negotiate = |request: &Request, mut response: Response| -> Result<Response, ErrorResponse> {
        let offered = request
            .headers()
            .get_all("sec-websocket-protocol")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .find_map(molf_proto::parse_subprotocol);
        let Some((_, encoding)) = offered else {
            let mut error = ErrorResponse::new(Some(format!(
                "molf daemon speaks protocol {} (json or msgpack)",
                molf_proto::PROTOCOL
            )));
            *error.status_mut() = tungstenite::http::StatusCode::BAD_REQUEST;
            return Err(error);
        };
        chosen = Some(encoding);
        response
            .headers_mut()
            .insert("sec-websocket-protocol", molf_proto::subprotocol(encoding).parse().expect("ascii"));
        Ok(response)
    };
    let socket = tungstenite::accept_hdr(stream, negotiate).map_err(|e| ProtocolError::Handshake(e.to_string()))?;
    let encoding: Encoding = chosen.expect("set by the handshake callback");
    Ok(Framed::new(socket, encoding))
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
        let fd = framed.raw_fd();
        let waker = self.outbox.waker();

        framed.send(&ServerMessage::Hello(ServerHello {
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            run: self.hub.run.clone(),
            uptime_secs: self.hub.started.elapsed().as_secs(),
            home: crate::hub::home().map(WirePath::new),
            mirror: true,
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
            self.push_mirrors(&mut framed)?;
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

    fn push_mirrors<S: Transport>(&mut self, framed: &mut Framed<S>) -> Result<(), ProtocolError> {
        for (id, mirroring) in self.mirrors.iter_mut() {
            let taken = match mirroring.entry.incarnation() == mirroring.incarnation {
                true => mirroring.mirror.take(),
                false => Err(Lost),
            };
            let items = match taken {
                Ok(items) => items,
                Err(Lost) => match start_mirror(&mirroring.entry, &self.outbox) {
                    Some((mirror, incarnation)) => {
                        mirroring.mirror = mirror;
                        mirroring.incarnation = incarnation;
                        mirroring.mirror.take().unwrap_or_default()
                    }
                    None => continue,
                },
            };
            if !items.is_empty() {
                let frames = items.into_iter().map(convert::mirror_frame).collect();
                framed.send(&ServerMessage::Update(Update::Mirror { session: *id, frames }))?;
            }
        }
        Ok(())
    }

    /// An error ends the connection: a guest that does anything but `Pair`
    /// (MB4), or a frame nobody should have sent.
    fn handle(&mut self, message: ClientMessage) -> Result<(), ProtocolError> {
        match gate(self.remote, &message) {
            Gate::Pass => {}
            Gate::Close(why) => return Err(ProtocolError::Handshake(why.into())),
            Gate::Pair(fingerprint) => {
                let ClientMessage::Request(request) = message else { unreachable!("gate pairs requests only") };
                return self.pair(request.id, fingerprint, request.call);
            }
            Gate::Refuse => {
                let ClientMessage::Request(request) = message else { unreachable!("gate refuses requests only") };
                self.outbox.reply(request.id, CallResult::Error(CallError::refused(RefusedReason::Remote)));
                return Ok(());
            }
        }
        match message {
            ClientMessage::Hello(hello) => {
                if hello.watcher {
                    self.hub.client_watches(self.client);
                }
                if let Some(Peer::Device(_)) = self.remote {
                    self.tell_mobile_settings();
                }
            }
            ClientMessage::Input { input } => self.input(input),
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

    /// The rows of extra keys are this host's to decide (MB6), and a paired
    /// phone's to know.
    fn tell_mobile_settings(&self) {
        let extra_keys = self.hub.config().extra_keys;
        self.outbox.update(Update::MobileSettings { extra_keys });
    }

    /// A guest's one call. Right, it is a device from here on and the
    /// connection goes on as a paired one; wrong, or anything else, and the
    /// connection ends.
    fn pair(&mut self, id: u32, fingerprint: molf_tls::Fingerprint, call: Call) -> Result<(), ProtocolError> {
        let Call::Pair { secret, name } = call else {
            self.outbox.reply(id, CallResult::Error(CallError::refused(RefusedReason::PairingClosed)));
            return Err(ProtocolError::Handshake("a call other than Pair from an unpaired certificate".into()));
        };
        match self.hub.remote().pair(fingerprint, &secret, name) {
            Ok(_) => {
                // The guest's slot goes free here, not in `pair`: a known
                // phone pairing again never took one.
                self.hub.remote().left(Peer::Guest(fingerprint));
                self.remote = Some(Peer::Device(fingerprint));
                self.guest_deadline = None;
                self.hub.set_remote(self.client, Peer::Device(fingerprint));
                self.outbox.reply(id, CallResult::Ok);
                self.tell_mobile_settings();
                Ok(())
            }
            Err(error) => {
                self.outbox.reply(id, CallResult::Error(error));
                Err(ProtocolError::Handshake("pairing failed".into()))
            }
        }
    }

    /// The session, from this connection's own attachments when it has one:
    /// input comes at typing speed, and every keystroke need not wait for
    /// the list's lock.
    fn entry(&self, session: SessionId) -> Result<Arc<Entry>, CallError> {
        match self.attachments.get(&session) {
            Some(attachment) => Ok(attachment.entry.clone()),
            None => self.hub.find(session),
        }
    }

    /// Input has no reply; its failures still have a voice (PR12).
    fn input(&mut self, input: Input) {
        let (input_id, session_id, incarnation) = (input.input_id(), input.session(), input.incarnation());
        tracing::debug!(session = session_id.0, incarnation, "input arrives");
        let reject =
            move |error: CallError| Update::InputRejected { input_id, session: session_id, incarnation, error };
        let entry = match self.entry(session_id) {
            Ok(entry) => entry,
            Err(error) => {
                tracing::debug!(session = session_id.0, error = error.to_string(), "input: no entry");
                return self.outbox.update(reject(error));
            }
        };
        let current = entry.incarnation();
        if current != incarnation {
            // Typed at a shell that is no longer there. It must not land in
            // the one that replaced it.
            tracing::debug!(session = session_id.0, sent = incarnation, current, "input: stale incarnation");
            return self.outbox.update(reject(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current)));
        }
        if self.attachments.get(&session_id).is_some_and(|a| a.observer)
            || self.mirrors.get(&session_id).is_some_and(|m| m.observer)
        {
            tracing::debug!(session = session_id.0, "input: observer");
            return self.outbox.update(reject(CallError::refused(RefusedReason::Observer)));
        }
        let Some(session) = entry.live().filter(|s| s.is_alive()) else {
            tracing::debug!(session = session_id.0, "input: process ended");
            return self.outbox.update(reject(CallError::failed("the process has ended")));
        };
        // The size follows whoever typed last (MB3): a showing of another
        // size takes the pty over with its first key, and gives it back the
        // same way. The other showings see a full screen of the new size.
        let showing = match self.mirrors.get(&session_id).filter(|m| !m.observer) {
            Some(mirroring) => Some((mirroring.cols, mirroring.rows)),
            None => self.attachments.get(&session_id).filter(|a| !a.observer).map(|a| (a.cols, a.rows)),
        };
        if let Some(size) = showing {
            let current = {
                let meta = entry.meta.lock().unwrap();
                (meta.cols, meta.rows)
            };
            if current != size {
                self.hub.resize(&entry, size.0, size.1);
            }
        }
        let answers = matches!(
            &input.3,
            InputEvent::Key(key) if key.action != molf_proto::KeyAction::Release
        ) || matches!(&input.3, InputEvent::Text { .. } | InputEvent::Paste { .. })
            || matches!(&input.3, InputEvent::Bytes { data } if !convert::reports_only(data));
        if answers {
            self.hub.typed_into(&entry);
        }
        let outcome = match input.3 {
            InputEvent::Key(key) => session.input_key(&molf_session::Key {
                key: key.key,
                mods: key.mods,
                text: key.text,
                action: convert::key_action(key.action),
            }),
            InputEvent::Text { text } => session.input_text(&text),
            InputEvent::Paste { data } => session.paste(&data),
            InputEvent::Mouse(mouse) => session.input_mouse(&convert::mouse(mouse)),
            InputEvent::Focus { focused } => session.input_focus(focused),
            InputEvent::Bytes { data } => session.write(&data),
        };
        match outcome {
            Ok(()) => {
                // A key press takes a scrolled view back to the bottom
                // (DM12): the picture changed although the program printed
                // nothing, and only then is it worth a frame of its own. At
                // the bottom the echo marks the session itself. Marked here
                // regardless, a pass another session's output starts now
                // would draw it with the echo not yet printed, and the pace
                // after that picture would hold the echo back a frame:
                // measured, 18 ms from keystroke to screen instead of 2 (D94),
                // and a p99 of 16 ms beside a busy session (research/perf).
                if !entry.published().screen.scrollback.at_bottom() {
                    entry.dirty.store(true, Ordering::Release);
                    self.hub.request_pump();
                }
            }
            Err(InputError::QueueFull) => self.outbox.update(reject(CallError::refused(RefusedReason::QueueFull))),
            Err(InputError::TooLarge) => self.outbox.update(reject(CallError::new(ErrorCode::TooLarge))),
            Err(InputError::Exited) => self.outbox.update(reject(CallError::failed("the process has ended"))),
        }
    }

    /// `None` means the reply is sent later by whoever finishes the work.
    fn call(&mut self, id: u32, call: Call) -> Option<CallResult> {
        let hub = self.hub.clone();
        let client = self.client;
        let ok = |result: Result<(), CallError>| match result {
            Ok(()) => CallResult::Ok,
            Err(error) => CallResult::Error(error),
        };
        Some(match call {
            Call::ConnectionStats => {
                let (pending_messages, high_water_messages) = self.outbox.stats();
                CallResult::ConnectionStats { pending_messages, high_water_messages }
            }
            Call::ListSessions => CallResult::Sessions { sessions: hub.snapshot() },
            Call::SubscribeSessions => {
                hub.subscribe(self.client, id);
                return None;
            }
            Call::Spawn(spawn) => match hub.spawn(spawn) {
                Ok(session) => CallResult::Spawned { session },
                Err(error) => CallResult::Error(error),
            },
            Call::RestartSession { session, incarnation, cwd } => match hub.restart(session, incarnation, cwd) {
                Ok(session) => CallResult::Spawned { session },
                Err(error) => CallResult::Error(error),
            },
            Call::Attach { session, cols, rows, interval_ms, observer, overscan } => {
                match self.attach(session, cols, rows, interval_ms, observer, overscan) {
                    Ok(result) => result,
                    Err(error) => CallResult::Error(error),
                }
            }
            Call::Mirror { session } => match self.mirror(session) {
                Ok(()) => CallResult::Ok,
                Err(error) => CallResult::Error(error),
            },
            Call::Detach { session } => {
                self.mirrors.remove(&session);
                if let Some(attachment) = self.attachments.remove(&session) {
                    attachment.entry.remove_watcher(self.client);
                    // A phone that goes to the background detaches (MB7);
                    // the live layer reads it here.
                    if self.remote.is_some() {
                        tracing::info!(session = session.0, "phone detached");
                    }
                }
                CallResult::Ok
            }
            Call::Resize { session, cols, rows, .. } if self.mirrors.contains_key(&session) => {
                ok(self.mirrored(session).map(|mirroring| {
                    mirroring.cols = cols;
                    mirroring.rows = rows;
                    hub.resize(&mirroring.entry, cols, rows);
                    hub.read_history(&mirroring.entry);
                }))
            }
            Call::Resize { session, cols, rows, overscan } => ok(self.interactive(session).map(|attachment| {
                attachment.cols = cols;
                attachment.rows = rows;
                attachment.entry.set_overscan(client, overscan);
                hub.resize(&attachment.entry, cols, rows);
                // A reflow reads every page back.
                hub.read_history(&attachment.entry);
                // The geometry moved, so whatever the client holds cannot be
                // patched. A new tracker turns the next update into a full one.
                attachment.tracker = ScreenTracker::with_overscan(overscan);
                attachment.seen_generation = None;
            })),
            Call::Rename { session, name } => ok(hub.rename(session, name)),
            Call::ReorderSession { session, index, pinned } => ok(hub.reorder(session, index, pinned)),
            Call::Kill { session, incarnation, if_idle } => {
                // Refused before anything is let go: the screen stays
                // attached for the question the window asks next.
                if if_idle && let Err(error) = hub.refuse_if_busy(session, incarnation) {
                    return Some(CallResult::Error(error));
                }
                if let Some(attachment) = self.attachments.remove(&session) {
                    attachment.entry.remove_watcher(self.client);
                }
                self.mirrors.remove(&session);
                ok(hub.kill(session, incarnation))
            }
            Call::MarkSeen { session } => ok(hub.mark_seen(session)),
            Call::SetColors { session, fg, bg, palette, accents } => {
                ok(hub.find(session).map(|entry| hub.set_colors(&entry, fg, bg, palette, accents)))
            }
            Call::Scroll { session, to } => ok(self.interactive(session).map(|attachment| {
                if let Some(live) = attachment.entry.live() {
                    live.scroll(convert::scroll(to));
                }
                hub.read_history(&attachment.entry);
                attachment.entry.dirty.store(true, Ordering::Release);
                // Rendered right here rather than on the next frame: this
                // is the one call a person makes with their hand on a wheel.
                attachment.entry.render();
            })),
            Call::Search { session, incarnation, query, query_revision, direction } => {
                match self.checked(session, incarnation) {
                    Err(error) => CallResult::Error(error),
                    Ok(entry) => {
                        let found = entry
                            .live()
                            .and_then(|live| live.search(&query, convert::direction(direction)))
                            .map(|m| SearchMatch { row: m.row, col: m.col, len: m.len });
                        hub.read_history(&entry);
                        // The engine has moved the viewport to the match, and
                        // the match is in that viewport's rows: the picture of
                        // it goes into the queue ahead of the answer, or the
                        // window would mark the match on the rows it had
                        // before the scroll.
                        entry.dirty.store(true, Ordering::Release);
                        entry.render();
                        self.flush_screen(session);
                        CallResult::Match { query_revision, found }
                    }
                }
            }
            Call::SearchClose { session } => ok(hub.find(session).map(|entry| {
                if let Some(live) = entry.live() {
                    live.search_close();
                }
                entry.dirty.store(true, Ordering::Release);
                hub.request_pump();
            })),
            Call::ReadSelection { session, incarnation, history_revision, start, end } => {
                match self.checked(session, incarnation) {
                    Err(error) => CallResult::Error(error),
                    Ok(entry) => match entry.live() {
                        None => CallResult::Error(CallError::new(ErrorCode::Missing)),
                        // The revision is checked and the rows are read under
                        // one lock of the engine: if rows have shifted since
                        // the person selected, copying would copy other text,
                        // and an eviction cannot slip in between (T6).
                        Some(live) => match live.read_text_at(history_revision, start, end) {
                            Ok(text) => {
                                hub.read_history(&entry);
                                CallResult::Text { text }
                            }
                            Err(_) => CallResult::Error(CallError::mismatch(
                                ErrorCode::Stale,
                                history_revision,
                                live.history_revision(),
                            )),
                        },
                    },
                }
            }
            Call::RegisterGui => ok(hub.register_gui(self.client)),
            Call::OpenWindow { request_id, cwd } => return hub.open_window(self.client, id, request_id, cwd),
            Call::WindowOpened { request_id } => {
                hub.window_opened(&request_id);
                CallResult::Ok
            }
            Call::Transcribe { audio } => {
                // Refused here rather than by the service: a request this
                // big is a mistake, and the service's answer to it would be
                // slower and less clear.
                if audio.len() > molf_voice::MAX_AUDIO_BYTES {
                    return Some(CallResult::Error(CallError::voice(VoiceFailure::TooLong)));
                }
                // Seconds at the service: on a thread, not on this
                // connection's, which has keystrokes to carry meanwhile. The
                // key is read now, so a key added to daemon.json since the
                // last request counts.
                let voice = hub.config().voice;
                // Off in daemon.json (V8): a client that heard so never asks;
                // one that did not is told, not served.
                if !voice.enabled {
                    return Some(CallResult::Error(CallError::voice(VoiceFailure::Disabled)));
                }
                let outbox = self.outbox.clone();
                let spawned = std::thread::Builder::new().name("transcribe".into()).spawn(move || {
                    let text = molf_voice::gemini::Request::from_settings(&voice).and_then(|request| {
                        let started = std::time::Instant::now();
                        let text = request.transcribe(&audio);
                        tracing::info!(
                            model = %request.model,
                            audio_bytes = audio.len(),
                            elapsed = ?started.elapsed(),
                            ok = text.is_ok(),
                            "transcribed"
                        );
                        text
                    });
                    outbox.reply(
                        id,
                        match text {
                            Ok(text) => CallResult::Text { text },
                            Err(error) => CallResult::Error(voice_error(error)),
                        },
                    );
                });
                match spawned {
                    Ok(_) => return None,
                    Err(error) => CallResult::Error(CallError::failed(format!("no thread for the request: {error}"))),
                }
            }
            Call::Report { lines } => {
                let reporter = match self.remote {
                    Some(Peer::Device(fingerprint)) => fingerprint.short(),
                    _ => "local".into(),
                };
                let log = hub.dirs.daemon_log().with_file_name(format!("phone-{reporter}.log"));
                ok(crate::reports::append(&log, &lines).map_err(|e| CallError::failed(e.to_string())))
            }
            Call::Upload { data, extension } => {
                if data.len() > crate::uploads::MAX_UPLOAD_BYTES {
                    tracing::warn!(bytes = data.len(), "upload refused: too large");
                    return Some(CallResult::Error(CallError::new(ErrorCode::TooLarge)));
                }
                match crate::uploads::store(&hub.dirs.uploads_dir(), &data, &extension, std::time::SystemTime::now()) {
                    Ok(path) => {
                        tracing::info!(bytes = data.len(), path = %path.display(), "uploaded");
                        CallResult::Text { text: path.display().to_string() }
                    }
                    Err(error) => {
                        tracing::warn!(bytes = data.len(), "upload not kept: {error}");
                        CallResult::Error(CallError::failed(format!("the upload was not kept: {error}")))
                    }
                }
            }
            Call::OpenPairing => match hub.remote().open_pairing(self.client) {
                Ok(result) => result,
                Err(error) => CallResult::Error(error),
            },
            // A paired phone that has forgotten this computer pairs again
            // through the window like anyone else: the code is the proof, and
            // the daemon remembering the phone is no reason to strand it
            // (D130). The window itself has nothing to pair.
            Call::Pair { secret, name } => match self.remote {
                Some(Peer::Device(fingerprint)) => ok(hub.remote().pair(fingerprint, &secret, name).map(drop)),
                _ => CallResult::Error(CallError::refused(RefusedReason::PairingClosed)),
            },
            Call::ListDevices => CallResult::Devices { devices: hub.devices() },
            Call::RevokeDevice { fingerprint } => ok(hub.remote().revoke(&fingerprint)),
            Call::SubscribeDaemonSettings => {
                hub.subscribe_settings(self.client, id);
                return None;
            }
            Call::EditDaemonSettings { edits } => ok(hub.settings().edit(edits)),
            Call::Agents { rescan: false } => CallResult::Agents { agents: hub.agents() },
            Call::Agents { rescan: true } => {
                // `--version` of a node CLI takes a while: answered from the
                // thread that asks it.
                let outbox = self.outbox.clone();
                hub.rescan_agents(move |agents| outbox.reply(id, CallResult::Agents { agents }));
                return None;
            }
            Call::RemoteStatus => CallResult::RemoteStatus(hub.remote_status()),
            Call::Shutdown => {
                tracing::info!("shutting down on request");
                // The answer means "heard"; the end itself is announced to
                // everyone and happens once the ptys are gone (DM4).
                let hub = hub.clone();
                std::thread::spawn(move || hub.shutdown());
                CallResult::Ok
            }
        })
    }

    fn attach(
        &mut self,
        session: SessionId,
        cols: u16,
        rows: u16,
        interval_ms: Option<u32>,
        observer: bool,
        overscan: u16,
    ) -> Result<CallResult, CallError> {
        let entry = self.hub.find(session)?;
        // One interactive showing per session, and it belongs to the GUI
        // (DM8). Anyone else looking while a GUI is there looks and does not
        // touch: no resize, no scroll, no typing.
        let observer = observer || self.hub.is_observer(self.client);
        if !observer {
            self.hub.resize(&entry, cols, rows);
        }
        entry.add_watcher(Watcher { client: self.client, waker: Arc::downgrade(&self.outbox.waker()), overscan });
        entry.dirty.store(true, Ordering::Release);
        entry.render();

        // A fresh tracker means the reply is a full screen, which is what
        // attaching is: the client has nothing, so patching is not on offer.
        // The screen, its generation and its incarnation are one reading: a
        // publish between separate reads would mark as seen a screen the
        // client never got.
        let mut tracker = ScreenTracker::with_overscan(overscan);
        let published = entry.published();
        let delta = tracker
            .delta(session, published.incarnation, &published.screen)
            .expect("a fresh tracker always yields a full screen");
        self.attachments.insert(
            session,
            Attachment {
                entry,
                tracker,
                interval: Duration::from_millis(interval_ms.unwrap_or(0) as u64),
                last_sent: Instant::now(),
                unacked: VecDeque::new(),
                seen_generation: Some(published.generation),
                incarnation: published.incarnation,
                observer,
                cols,
                rows,
            },
        );
        Ok(CallResult::Screen { screen: delta })
    }

    /// The newest picture of one attached session, queued now — so that a
    /// reply queued after it reaches the client after the screen it speaks
    /// about. Only this attachment, and only through the queue: moving every
    /// screen ahead of replies would overtake the answer to `Attach`, which
    /// must arrive before the deltas that patch it.
    ///
    /// It does not wait for the last screen's ack: the answer must not speak
    /// of a picture the client does not have. One more screen in flight,
    /// and only on a search.
    fn flush_screen(&mut self, session: SessionId) {
        if let Some(attachment) = self.attachments.get_mut(&session)
            && let Some(delta) = attachment.catch_up(session, Instant::now())
        {
            self.outbox.update(Update::Screen { delta });
        }
    }

    fn mirror(&mut self, session: SessionId) -> Result<(), CallError> {
        let entry = self.hub.find(session)?;
        let (mirror, incarnation) = start_mirror(&entry, &self.outbox)
            .ok_or_else(|| CallError::failed("the session has no terminal to mirror"))?;
        let (cols, rows) = {
            let meta = entry.meta.lock().unwrap();
            (meta.cols, meta.rows)
        };
        let observer = self.hub.is_observer(self.client);
        self.mirrors.insert(session, Mirroring { entry, mirror, incarnation, observer, cols, rows });
        Ok(())
    }

    fn mirrored(&mut self, session: SessionId) -> Result<&mut Mirroring, CallError> {
        match self.mirrors.get_mut(&session) {
            Some(mirroring) if mirroring.observer => Err(CallError::refused(RefusedReason::Observer)),
            Some(mirroring) => Ok(mirroring),
            None => Err(CallError::new(ErrorCode::NoSuchSession).with_message("not mirrored")),
        }
    }

    fn interactive(&mut self, session: SessionId) -> Result<&mut Attachment, CallError> {
        match self.attachments.get_mut(&session) {
            Some(attachment) if attachment.observer => Err(CallError::refused(RefusedReason::Observer)),
            Some(attachment) => Ok(attachment),
            None => Err(CallError::new(ErrorCode::NoSuchSession).with_message("not attached")),
        }
    }

    fn checked(&self, session: SessionId, incarnation: u32) -> Result<Arc<Entry>, CallError> {
        let entry = self.hub.find(session)?;
        let current = entry.incarnation();
        if current != incarnation {
            return Err(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current));
        }
        Ok(entry)
    }
}
