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
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_proto::{
    Call, CallError, CallResult, ClientMessage, Encoding, ErrorCode, Framed, Input, InputEvent, ProtocolError,
    RefusedReason, ScreenDelta, ScreenTracker, SearchMatch, ServerHello, ServerMessage, SessionId, Update,
};
use molf_session::InputError;

use crate::{
    convert,
    entry::{Entry, Watcher},
    hub::{Hub, Outbox},
};
use molf_platform::wake::{self, Ready, WakeReader};

/// What this build actually serves (PR5). A client uses the intersection.
pub const SERVED: &[&str] = molf_proto::CAPABILITIES;

/// While draining what the socket has buffered, a read waits at most this
/// long for the rest of a frame before the loop goes back to `poll`.
const READ_SLICE: Duration = Duration::from_millis(1);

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

struct Connection {
    hub: Arc<Hub>,
    client: u64,
    outbox: Outbox,
    attachments: HashMap<SessionId, Attachment>,
    /// Until the client says what it understands, assume the least.
    scroll_allowed: bool,
    links_allowed: bool,
    cells_allowed: bool,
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

pub fn serve(listener: UnixListener, hub: Arc<Hub>) {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(error) => {
                // Out of descriptors, `accept` fails at once and keeps
                // failing; retried without a pause it is a core spinning at
                // full speed until some connection ends.
                eprintln!("accept failed: {error}");
                std::thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
        };
        let (waker, wake_reader) = match wake::pair() {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("connection refused: {error}");
                continue;
            }
        };
        let (sender, receiver) = channel::<ServerMessage>();
        let outbox = Outbox::new(sender, Arc::new(waker));
        // Counted here, before the handshake and before the thread: the idle
        // check counts clients under the same lock, and a connection it did
        // not count could be talking to a daemon that has decided to leave
        // (DM3).
        let client = hub.add_client(outbox.clone());
        let hub = hub.clone();
        std::thread::Builder::new()
            .name("connection".into())
            .spawn(move || {
                let mut connection = Connection {
                    hub: hub.clone(),
                    client,
                    outbox,
                    attachments: HashMap::new(),
                    scroll_allowed: false,
                    links_allowed: false,
                    cells_allowed: false,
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
                    eprintln!("connection ended: {error}");
                }
            })
            .expect("connection thread");
    }
}

/// How long `serve` waits after a failed `accept` before the next one.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// Picks the encoding out of the WebSocket handshake (PR2). A peer speaking a
/// protocol this build cannot read is refused by the handshake itself, before
/// it has sent a message anybody might half-understand.
struct Negotiate {
    chosen: Arc<std::sync::Mutex<Option<Encoding>>>,
}

impl tungstenite::handshake::server::Callback for Negotiate {
    fn on_request(
        self,
        request: &tungstenite::handshake::server::Request,
        mut response: tungstenite::handshake::server::Response,
    ) -> Result<tungstenite::handshake::server::Response, tungstenite::handshake::server::ErrorResponse> {
        let offered = request
            .headers()
            .get_all("sec-websocket-protocol")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .filter_map(molf_proto::parse_subprotocol)
            .next();
        let Some((_, encoding)) = offered else {
            let mut error = tungstenite::handshake::server::ErrorResponse::new(Some(format!(
                "molf daemon speaks protocol {} (json or msgpack)",
                molf_proto::PROTOCOL
            )));
            *error.status_mut() = tungstenite::http::StatusCode::BAD_REQUEST;
            return Err(error);
        };
        *self.chosen.lock().unwrap() = Some(encoding);
        response
            .headers_mut()
            .insert("sec-websocket-protocol", molf_proto::subprotocol(encoding).parse().expect("ascii"));
        Ok(response)
    }
}

impl Connection {
    fn run(
        &mut self,
        stream: UnixStream,
        receiver: Receiver<ServerMessage>,
        mut wake_reader: WakeReader,
    ) -> Result<(), ProtocolError> {
        let chosen = Arc::new(std::sync::Mutex::new(None));
        let socket = tungstenite::accept_hdr(stream, Negotiate { chosen: chosen.clone() })
            .map_err(|e| ProtocolError::Handshake(e.to_string()))?;
        let encoding = chosen.lock().unwrap().expect("set by the handshake callback");
        let mut framed = Framed::new(socket, encoding);
        framed.get_mut().set_read_timeout(Some(READ_SLICE)).map_err(|e| ProtocolError::Io(e.to_string()))?;
        let fd = framed.get_mut().as_raw_fd();
        let waker = self.outbox.waker();

        framed.send(&ServerMessage::Hello(ServerHello {
            protocol: molf_proto::PROTOCOL,
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            capabilities: SERVED.iter().map(|s| s.to_string()).collect(),
            run: self.hub.run.clone(),
            uptime_secs: self.hub.started.elapsed().as_secs(),
        }))?;
        loop {
            // Everything the socket has for us.
            loop {
                match framed.recv::<ClientMessage>() {
                    Ok(Some(message)) => self.handle(message),
                    Ok(None) => {}
                    Err(ProtocolError::WouldBlock) => break,
                    // A frame that does not decode is refused, and the
                    // connection with it (PR6): nothing after it can be
                    // trusted to mean what it says.
                    Err(other) => return Err(other),
                }
            }
            // Replies and updates queued by anybody, in the order queued.
            while let Ok(message) = receiver.try_recv() {
                framed.send(&message)?;
                self.outbox.delivered();
            }
            let next_due = self.push_screens(&mut framed)?;
            match wake_reader.wait(fd, &waker, next_due).map_err(|e| ProtocolError::Io(e.to_string()))? {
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
                self.scroll_allowed = hello.capabilities.iter().any(|c| c == "screen.scroll");
                self.links_allowed = hello.capabilities.iter().any(|c| c == "screen.links");
                self.cells_allowed = hello.capabilities.iter().any(|c| c == "screen.cells");
            }
            ClientMessage::Input { input } => self.input(input),
            ClientMessage::Request(request) => {
                if let Some(result) = self.call(request.id, request.call) {
                    self.outbox.reply(request.id, result);
                }
            }
        }
    }

    /// Input has no reply; its failures still have a voice (PR12).
    fn input(&mut self, input: Input) {
        let (input_id, session_id, incarnation) = (input.input_id(), input.session(), input.incarnation());
        let reject = move |error: CallError| Update::InputRejected { input_id, session: session_id, incarnation, error };
        let Some(entry) = self.hub.get(input.session()) else {
            return self.outbox.update(reject(CallError::new(ErrorCode::NoSuchSession)));
        };
        let current = entry.incarnation();
        if current != input.incarnation() {
            // Typed at a shell that is no longer there. It must not land in
            // the one that replaced it.
            return self.outbox.update(reject(CallError::mismatch(ErrorCode::StaleIncarnation, input.incarnation(), current)));
        }
        if self.attachments.get(&input.session()).is_some_and(|a| a.observer) {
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
                // A key press takes the view back to the bottom (DM12); the
                // picture changed although the program printed nothing.
                entry.dirty.store(true, std::sync::atomic::Ordering::Release);
                self.hub.request_pump();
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
            Call::SubscribeSessions => CallResult::Sessions { sessions: hub.subscribe(self.client) },
            Call::Spawn(spawn) => match hub.spawn(spawn) {
                Ok(session) => CallResult::Spawned { session },
                Err(error) => CallResult::Error(error),
            },
            Call::RestartSession { session, expected_incarnation, cwd } => {
                match hub.restart(session, expected_incarnation, cwd) {
                    Ok(session) => CallResult::Spawned { session },
                    Err(error) => CallResult::Error(error),
                }
            }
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
                if let Some(live) = attachment.entry.live() {
                    live.resize(cols, rows);
                }
                {
                    let mut meta = attachment.entry.meta.lock().unwrap();
                    meta.cols = cols;
                    meta.rows = rows;
                }
                // The geometry moved, so whatever the client holds cannot be
                // patched. Forgetting it turns the next update into a full one.
                attachment.tracker.reset();
                attachment.seen_generation = None;
                attachment.entry.dirty.store(true, std::sync::atomic::Ordering::Release);
                hub.request_pump();
            })),
            Call::Rename { session, name } => ok(hub.rename(session, name)),
            Call::ReorderSession { session, index } => ok(hub.reorder(session, index)),
            Call::Kill { session, expected_incarnation } => {
                if let Some(attachment) = self.attachments.remove(&session) {
                    attachment.entry.remove_watcher(self.client);
                }
                ok(hub.kill(session, expected_incarnation))
            }
            Call::MarkSeen { session } => ok(hub.mark_seen(session)),
            Call::SetColors { session, fg, bg, palette } => ok(hub.find(session).map(|entry| {
                {
                    let mut meta = entry.meta.lock().unwrap();
                    meta.colors = Some((fg, bg));
                    if palette.is_some() {
                        meta.palette = palette;
                    }
                }
                if let Some(live) = entry.live() {
                    live.set_colors(convert::to_rgb(fg), convert::to_rgb(bg));
                    if let Some(colors) = palette {
                        live.set_palette(colors.map(convert::to_rgb));
                    }
                }
                entry.dirty.store(true, std::sync::atomic::Ordering::Release);
                hub.request_pump();
            })),
            // A place in the history a newer client invented: said, not
            // silently taken as done.
            Call::Scroll { session, to } => match convert::scroll(to) {
                None => CallResult::Error(CallError::new(ErrorCode::Unsupported)),
                Some(scroll) => ok(self.interactive(session).map(|attachment| {
                    if let Some(live) = attachment.entry.live() {
                        live.scroll(scroll);
                    }
                    attachment.entry.dirty.store(true, std::sync::atomic::Ordering::Release);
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
                        // The engine has moved the viewport to the match, and
                        // the match is in that viewport's rows: the picture of
                        // it goes into the queue ahead of the answer, or the
                        // window would mark the match on the rows it had
                        // before the scroll.
                        entry.dirty.store(true, std::sync::atomic::Ordering::Release);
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
                entry.dirty.store(true, std::sync::atomic::Ordering::Release);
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
                            Ok(text) => CallResult::Text { text },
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
            Call::Shutdown => {
                eprintln!("shutting down on request");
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
        // (DM10). Anyone else looking while a GUI is there looks and does not
        // touch: no resize, no scroll, no typing.
        let observer = observer || (self.hub.gui_registered() && !self.hub.is_gui(self.client));
        if !observer {
            if let Some(live) = entry.live() {
                live.resize(cols, rows);
            }
            let mut meta = entry.meta.lock().unwrap();
            meta.cols = cols;
            meta.rows = rows;
        }
        entry.add_watcher(Watcher { client: self.client, interactive: !observer, waker: Arc::downgrade(&self.outbox.waker()) });
        entry.dirty.store(true, std::sync::atomic::Ordering::Release);
        entry.render();

        // A fresh tracker means the reply is a full screen, which is what
        // attaching is: the client has nothing, so patching is not on offer.
        // The screen, its generation and its incarnation are one reading: a
        // publish between separate reads would mark as seen a screen the
        // client never got.
        let mut tracker = ScreenTracker::new(self.scroll_allowed)
            .with_links(self.links_allowed)
            .with_cells(self.cells_allowed);
        let published = entry.published();
        let delta = tracker
            .delta(session, published.incarnation, &published.screen)
            .expect("a fresh tracker always yields a full screen");
        self.attachments.insert(
            session,
            Attachment {
                entry: entry.clone(),
                tracker,
                interval: Duration::from_millis(interval_ms.unwrap_or(0) as u64),
                last_sent: Instant::now(),
                seen_generation: Some(published.generation),
                incarnation: published.incarnation,
                observer,
            },
        );
        if !observer {
            // Somebody shows it now: the list's "not open" mark may change.
            self.hub.changed(&entry);
        }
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
