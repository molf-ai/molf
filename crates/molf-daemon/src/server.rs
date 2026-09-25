//! Accepting clients and serving them (PR).
//!
//! One thread per connection, blocked in `poll` on the socket and on a wake-up
//! pipe: it reads what the client says, and writes whatever anybody has put in
//! its outbox — replies, the list, agents — and the screens of the sessions it
//! is attached to. A slow client holds up only its own thread; the
//! screens it missed collapse into the newest one, because a tracker diffs
//! against what was last *sent*, not against what was last produced (PR10).

use std::{
    collections::HashMap,
    os::{
        fd::AsRawFd,
        unix::net::{UnixListener, UnixStream},
    },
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
    RefusedReason, ScreenDelta, ScreenTracker, SearchMatch, ServerHello, ServerMessage, SessionId, Update,
    VoiceFailure,
};
use molf_session::InputError;

use crate::{
    convert,
    entry::{Entry, Watcher},
    hub::Hub,
    registry::Outbox,
};

/// How long a new connection may take to finish its handshake. It is counted
/// as a client from the moment it is accepted (see `serve`), and a client
/// keeps the daemon from leaving when idle: a stray connection that never
/// says anything must not keep it alive for ever. Generous next to what a
/// handshake over a local socket takes, which is well under a millisecond
/// (A7: nothing waits without a bound).
const HANDSHAKE_WAIT: Duration = Duration::from_secs(2);

/// How long `serve` waits after a failed `accept` before the next one.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// One session watched by one client, at the pace that client asked for.
struct Attachment {
    entry: Arc<Entry>,
    tracker: ScreenTracker,
    interval: Duration,
    last_sent: Instant,
    seen_generation: Option<u64>,
    incarnation: u32,
    observer: bool,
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
        Some(delta)
    }
}

/// What the client said it understands (PR5). Until it says, the least.
#[derive(Default)]
struct Understands {
    scroll: bool,
    links: bool,
}

struct Connection {
    hub: Arc<Hub>,
    client: u64,
    outbox: Outbox,
    attachments: HashMap<SessionId, Attachment>,
    understands: Understands,
}

pub fn serve(listener: UnixListener, hub: Arc<Hub>) {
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
        let (waker, wake_reader) = match wake::pair() {
            Ok(pair) => pair,
            Err(error) => {
                tracing::error!("connection refused: {error}");
                continue;
            }
        };
        let (sender, receiver) = channel::<ServerMessage>();
        let outbox = Outbox::new(sender, Arc::new(waker));
        // Counted here, before the handshake and before the thread: the idle
        // check counts clients under the same lock, and a connection it did
        // not count could be talking to a daemon that has decided to leave
        // (DM3).
        let Some(client) = hub.add_client(outbox.clone()) else {
            // Leaving: the connection closes unanswered, and its client
            // starts the next daemon as after any other lost connection.
            continue;
        };
        let hub = hub.clone();
        std::thread::Builder::new()
            .name("connection".into())
            .spawn(move || {
                let mut connection = Connection {
                    hub: hub.clone(),
                    client,
                    outbox,
                    attachments: HashMap::new(),
                    understands: Understands::default(),
                };
                let result = connection.run(stream, receiver, wake_reader);
                for (_, attachment) in connection.attachments.drain() {
                    attachment.entry.remove_watcher(client);
                }
                hub.remove_client(client);
                if let Err(error) = result
                    && !matches!(error, ProtocolError::Closed)
                {
                    // The kind of failure, never what was in the frames (DM3).
                    tracing::warn!("connection ended: {error}");
                }
            })
            .expect("connection thread");
    }
}

/// What the speech request could not do, as the protocol says it (V6). The
/// recorder's failures never reach here: the recorder is the window's.
fn voice_error(error: molf_voice::Error) -> CallError {
    use molf_voice::Error;
    match error {
        Error::NoApiKey => CallError::voice(VoiceFailure::NoApiKey),
        Error::TooLong => CallError::voice(VoiceFailure::TooLong),
        Error::Transport(message) => CallError::voice(VoiceFailure::Transport { message }),
        Error::Service { status, message } => CallError::voice(VoiceFailure::Refused { status, message }),
        Error::RecorderStart(message) | Error::RecorderExited(message) => CallError::failed(message),
    }
}

/// Picks the encoding out of the WebSocket handshake (PR2). A peer speaking a
/// protocol this build cannot read is refused by the handshake itself, before
/// it has sent a message anybody might half-understand.
fn handshake(stream: UnixStream) -> Result<Framed<UnixStream>, ProtocolError> {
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
    fn run(
        &mut self,
        stream: UnixStream,
        receiver: Receiver<ServerMessage>,
        mut wake_reader: WakeReader,
    ) -> Result<(), ProtocolError> {
        stream.set_read_timeout(Some(HANDSHAKE_WAIT))?;
        let mut framed = handshake(stream)?;
        // The waiting is `poll`'s; reads only take what is there (try_recv).
        framed.get_mut().set_read_timeout(None)?;
        let fd = framed.get_mut().as_raw_fd();
        let waker = self.outbox.waker();

        framed.send(&ServerMessage::Hello(ServerHello {
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            capabilities: molf_proto::CAPABILITIES.iter().map(|s| s.to_string()).collect(),
            run: self.hub.run.clone(),
            uptime_secs: self.hub.started.elapsed().as_secs(),
        }))?;
        loop {
            // Everything the socket has for us.
            loop {
                match framed.try_recv::<ClientMessage>() {
                    Ok(Recv::Message(message)) => self.handle(message),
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
            let next_due = self.push_screens(&mut framed)?;
            match wake_reader.wait(fd, &waker, next_due)? {
                Ready::Socket | Ready::Woken | Ready::Timeout => {}
            }
        }
    }

    /// Screens that moved since this connection last sent one, no faster than
    /// the client asked. Returns how long until a held-back screen is due.
    fn push_screens(&mut self, framed: &mut Framed<UnixStream>) -> Result<Option<Duration>, ProtocolError> {
        let now = Instant::now();
        let mut next_due: Option<Duration> = None;
        for (id, attachment) in self.attachments.iter_mut() {
            if attachment.seen_generation == Some(attachment.entry.generation()) {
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

    fn handle(&mut self, message: ClientMessage) {
        match message {
            // A client one version ahead of us. Dropping the message is the
            // contract; dropping the connection would make every upgrade a
            // flag day.
            ClientMessage::Unknown => {}
            ClientMessage::Hello(hello) => {
                let named = |capability: &str| hello.capabilities.iter().any(|c| c == capability);
                self.understands = Understands { scroll: named("screen.scroll"), links: named("screen.links") };
                if hello.watcher {
                    self.hub.client_watches(self.client);
                }
            }
            ClientMessage::Input { input } => self.input(input),
            ClientMessage::Request(request) => {
                if let Some(result) = self.call(request.id, request.call) {
                    self.outbox.reply(request.id, result);
                }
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
        let reject =
            move |error: CallError| Update::InputRejected { input_id, session: session_id, incarnation, error };
        let entry = match self.entry(session_id) {
            Ok(entry) => entry,
            Err(error) => return self.outbox.update(reject(error)),
        };
        let current = entry.incarnation();
        if current != incarnation {
            // Typed at a shell that is no longer there. It must not land in
            // the one that replaced it.
            return self.outbox.update(reject(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current)));
        }
        if self.attachments.get(&session_id).is_some_and(|a| a.observer) {
            return self.outbox.update(reject(CallError::refused(RefusedReason::Observer)));
        }
        let Some(session) = entry.live().filter(|s| s.is_alive()) else {
            return self.outbox.update(reject(CallError::failed("the process has ended")));
        };
        let answers = matches!(
            &input.3,
            InputEvent::Key(key) if key.action != molf_proto::KeyAction::Release
        ) || matches!(&input.3, InputEvent::Text { .. } | InputEvent::Paste { .. });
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
            InputEvent::Unknown => Ok(()),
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
        let ok = |result: Result<(), CallError>| match result {
            Ok(()) => CallResult::Ok,
            Err(error) => CallResult::Error(error),
        };
        Some(match call {
            // Known to a newer client, not to us: said so, with the caller's
            // id, instead of leaving it to wait for ever (PR6).
            Call::Unknown => CallResult::Error(CallError::new(ErrorCode::Unsupported)),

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
            Call::Attach { session, cols, rows, interval_ms, observer } => {
                match self.attach(session, cols, rows, interval_ms, observer) {
                    Ok(result) => result,
                    Err(error) => CallResult::Error(error),
                }
            }
            Call::Detach { session } => {
                if let Some(attachment) = self.attachments.remove(&session) {
                    attachment.entry.remove_watcher(self.client);
                }
                CallResult::Ok
            }
            Call::Resize { session, cols, rows } => ok(self.interactive(session).map(|attachment| {
                hub.resize(&attachment.entry, cols, rows);
                // A reflow reads every page back.
                hub.read_history(&attachment.entry);
                // The geometry moved, so whatever the client holds cannot be
                // patched. Forgetting it turns the next update into a full one.
                attachment.tracker.reset();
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
                ok(hub.kill(session, incarnation))
            }
            Call::MarkSeen { session } => ok(hub.mark_seen(session)),
            Call::SetColors { session, fg, bg, palette } => {
                ok(hub.find(session).map(|entry| hub.set_colors(&entry, fg, bg, palette)))
            }
            // A place in the history a newer client invented: said, not
            // silently taken as done.
            Call::Scroll { session, to } => match convert::scroll(to) {
                None => CallResult::Error(CallError::new(ErrorCode::Unsupported)),
                Some(scroll) => ok(self.interactive(session).map(|attachment| {
                    if let Some(live) = attachment.entry.live() {
                        live.scroll(scroll);
                    }
                    hub.read_history(&attachment.entry);
                    attachment.entry.dirty.store(true, Ordering::Release);
                    // Rendered right here rather than on the next frame: this
                    // is the one call a person makes with their hand on a wheel.
                    attachment.entry.render();
                })),
            },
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
    ) -> Result<CallResult, CallError> {
        let entry = self.hub.find(session)?;
        // One interactive showing per session, and it belongs to the GUI
        // (DM8). Anyone else looking while a GUI is there looks and does not
        // touch: no resize, no scroll, no typing.
        let observer = observer || self.hub.is_observer(self.client);
        if !observer {
            self.hub.resize(&entry, cols, rows);
        }
        entry.add_watcher(Watcher { client: self.client, waker: Arc::downgrade(&self.outbox.waker()) });
        entry.dirty.store(true, Ordering::Release);
        entry.render();

        // A fresh tracker means the reply is a full screen, which is what
        // attaching is: the client has nothing, so patching is not on offer.
        // The screen, its generation and its incarnation are one reading: a
        // publish between separate reads would mark as seen a screen the
        // client never got.
        let mut tracker = ScreenTracker::new(self.understands.scroll).with_links(self.understands.links);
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
                seen_generation: Some(published.generation),
                incarnation: published.incarnation,
                observer,
            },
        );
        Ok(CallResult::Screen { screen: delta })
    }

    /// The newest picture of one attached session, queued now — so that a
    /// reply queued after it reaches the client after the screen it speaks
    /// about. Only this attachment, and only through the queue: moving every
    /// screen ahead of replies would overtake the answer to `Attach`, which
    /// must arrive before the deltas that patch it.
    fn flush_screen(&mut self, session: SessionId) {
        if let Some(attachment) = self.attachments.get_mut(&session)
            && let Some(delta) = attachment.catch_up(session, Instant::now())
        {
            self.outbox.update(Update::Screen { delta });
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
