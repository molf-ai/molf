//! Accepting clients and serving them (PR).
//!
//! One thread per connection, blocked in `poll` on the socket and on a wake-up
//! pipe: it reads what the client says, and writes whatever anybody has put in
//! its outbox — replies, the map, git, documents — and the screens of the
//! sessions it is attached to. A slow client holds up only its own thread; the
//! screens it missed collapse into the newest one, because a tracker diffs
//! against what was last *sent*, not against what was last produced (PR10).

use std::{
    collections::HashMap,
    os::{
        fd::AsRawFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{Arc, mpsc::channel},
    time::{Duration, Instant},
};

use molf_documents::DocKey;
use molf_git::{CommitRequest, Expected, StageRequest};
use molf_proto::{
    Call, CallError, CallResult, ClientMessage, Encoding, ErrorCode, Framed, GitStageExpectation,
    Input, InputEvent, ProtocolError, RefusedReason, ScreenTracker, ScrollTo, SearchMatch,
    ServerHello, ServerMessage, SessionId, Update, WirePath,
};
use molf_session::InputError;

use crate::{
    entry::{Entry, Watcher},
    hub::{Hub, Outbox},
    pump,
};
use molf_proto::wake::{self, Ready};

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
}

pub fn serve(listener: UnixListener, hub: Arc<Hub>) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let hub = hub.clone();
        std::thread::Builder::new()
            .name("connection".into())
            .spawn(move || {
                if let Err(error) = connection(stream, &hub)
                    && !matches!(error, ProtocolError::Closed)
                {
                    // The kind of failure, never what was in the frames (DM3).
                    eprintln!("connection ended: {error}");
                }
            })
            .expect("connection thread");
    }
}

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

fn connection(stream: UnixStream, hub: &Arc<Hub>) -> Result<(), ProtocolError> {
    let chosen = Arc::new(std::sync::Mutex::new(None));
    let socket = tungstenite::accept_hdr(stream, Negotiate { chosen: chosen.clone() })
        .map_err(|e| ProtocolError::Handshake(e.to_string()))?;
    let encoding = chosen.lock().unwrap().expect("set by the handshake callback");
    let mut framed = Framed::new(socket, encoding);
    framed.get_mut().set_read_timeout(Some(READ_SLICE)).map_err(|e| ProtocolError::Io(e.to_string()))?;
    let fd = framed.get_mut().as_raw_fd();

    let (waker, mut wake_reader) = wake::pair().map_err(|e| ProtocolError::Io(e.to_string()))?;
    let waker = Arc::new(waker);
    let (sender, receiver) = channel::<ServerMessage>();
    let outbox = Outbox::new(sender, waker.clone());
    let client = hub.add_client(outbox.clone());
    if let Some(services) = hub.services.get() {
        services.add_client(client, outbox.clone());
    }

    let mut connection = Connection {
        hub: hub.clone(),
        client,
        outbox,
        attachments: HashMap::new(),
        scroll_allowed: false,
        links_allowed: false,
    };

    let result = (|| {
        framed.send(&ServerMessage::Hello(ServerHello {
            protocol: molf_proto::PROTOCOL,
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            capabilities: SERVED.iter().map(|s| s.to_string()).collect(),
            run: hub.run.clone(),
            uptime_secs: hub.started.elapsed().as_secs(),
        }))?;
        loop {
            // Everything the socket has for us.
            loop {
                match framed.recv::<ClientMessage>() {
                    Ok(Some(message)) => connection.handle(message),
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
                connection.outbox.delivered();
            }
            let next_due = connection.push_screens(&mut framed)?;
            match wake_reader.wait(fd, &waker, next_due).map_err(|e| ProtocolError::Io(e.to_string()))? {
                Ready::Socket | Ready::Woken | Ready::Timeout => {}
            }
        }
    })();

    for (_, attachment) in connection.attachments.drain() {
        attachment.entry.remove_watcher(client);
    }
    if let Some(services) = hub.services.get() {
        services.remove_client(client);
    }
    hub.remove_client(client);
    result
}

impl Connection {
    /// Screens that moved since this connection last sent one, no faster than
    /// the client asked. Returns how long until a held-back screen is due.
    fn push_screens(&mut self, framed: &mut Framed<UnixStream>) -> Result<Option<Duration>, ProtocolError> {
        let now = Instant::now();
        let mut next_due: Option<Duration> = None;
        for (id, attachment) in self.attachments.iter_mut() {
            let generation = attachment.entry.generation();
            if attachment.seen_generation == Some(generation) {
                continue;
            }
            let since = now.duration_since(attachment.last_sent);
            if since < attachment.interval {
                let wait = attachment.interval - since;
                next_due = Some(next_due.map_or(wait, |d| d.min(wait)));
                continue;
            }
            let incarnation = attachment.entry.incarnation();
            if incarnation != attachment.incarnation {
                // Another process draws here now: what the client holds is a
                // picture of the old one and cannot be patched.
                attachment.tracker.reset();
                attachment.incarnation = incarnation;
            }
            attachment.seen_generation = Some(generation);
            if let Some(delta) = attachment.tracker.delta(*id, incarnation, &attachment.entry.screen()) {
                attachment.last_sent = now;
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
                action: match key.action {
                    molf_proto::KeyAction::Press => molf_session::KeyAction::Press,
                    molf_proto::KeyAction::Repeat => molf_session::KeyAction::Repeat,
                    molf_proto::KeyAction::Release => molf_session::KeyAction::Release,
                },
            }),
            InputEvent::Text { text } => session.input_text(&text),
            InputEvent::Paste { data } => session.paste(&data),
            InputEvent::Mouse(mouse) => session.input_mouse(&crate::convert::mouse(mouse)),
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
            Call::ListSessions => {
                let (sessions, map) = hub.snapshot();
                CallResult::Sessions { sessions, map }
            }
            Call::SubscribeSessions => {
                let (sessions, map) = hub.subscribe(self.client);
                CallResult::Sessions { sessions, map }
            }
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
            Call::MoveSession { session, home } => ok(hub.move_session(session, home)),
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
                        meta.palette = palette.clone();
                    }
                }
                if let Some(live) = entry.live() {
                    live.set_colors(pump::to_rgb(fg), pump::to_rgb(bg));
                    if let Some(colors) = palette.and_then(|p| <[u32; 16]>::try_from(p).ok()) {
                        live.set_palette(colors.map(pump::to_rgb));
                    }
                }
                entry.dirty.store(true, std::sync::atomic::Ordering::Release);
                hub.request_pump();
            })),
            Call::Scroll { session, to } => ok(self.interactive(session).map(|attachment| {
                let scroll = match to {
                    ScrollTo::Top => molf_session::Scroll::Top,
                    ScrollTo::Bottom => molf_session::Scroll::Bottom,
                    ScrollTo::By { rows } => molf_session::Scroll::By(rows),
                    ScrollTo::Row { row } => molf_session::Scroll::Row(row),
                    ScrollTo::Unknown => return,
                };
                if let Some(live) = attachment.entry.live() {
                    live.scroll(scroll);
                }
                attachment.entry.dirty.store(true, std::sync::atomic::Ordering::Release);
                // Pumped right here rather than on the next frame: this is the
                // one call a person makes with their hand on a wheel.
                pump::pump_once(&hub);
            })),
            Call::Search { session, incarnation, query, query_revision, direction } => {
                match self.checked(session, incarnation) {
                    Err(error) => CallResult::Error(error),
                    Ok(entry) => {
                        let direction = match direction {
                            molf_proto::SearchDirection::Backward => molf_session::SearchDirection::Backward,
                            molf_proto::SearchDirection::Forward => molf_session::SearchDirection::Forward,
                        };
                        let found = entry.live().and_then(|live| live.search(&query, direction)).map(|m| {
                            SearchMatch { row: m.row, col: m.col, len: m.len }
                        });
                        // The engine has moved the viewport to the match; the
                        // picture of it goes out before the answer is used.
                        entry.dirty.store(true, std::sync::atomic::Ordering::Release);
                        pump::pump_once(&hub);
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
            Call::ClearScrollback { session } => ok(hub.find(session).map(|entry| {
                if let Some(live) = entry.live() {
                    live.clear_scrollback();
                }
                entry.dirty.store(true, std::sync::atomic::Ordering::Release);
                hub.request_pump();
            })),

            Call::CreateProject { root } => ok(hub.create_project(&root)),
            Call::RemoveProject { root } => ok(hub.remove_project(&root)),
            Call::RenameProject { root, name } => ok(hub.rename_project(&root, name)),
            Call::CheckProjectPath { path } => CallResult::PathCheck(hub.check_project_path(&path)),

            Call::RegisterGui => ok(hub.register_gui(self.client)),
            Call::OpenWindow { request_id, cwd } => return hub.open_window(self.client, id, request_id, cwd),
            Call::WindowOpened { request_id } => {
                hub.window_opened(&request_id);
                CallResult::Ok
            }
            Call::Shutdown => {
                eprintln!("shutting down on request");
                // The answer means "heard"; the end itself is announced to
                // everyone and happens once the ptys are gone (DM5).
                let hub = hub.clone();
                std::thread::spawn(move || hub.shutdown());
                CallResult::Ok
            }

            other => return self.service_call(id, other),
        })
    }

    /// Git, files and documents: everything that may touch a disk runs off
    /// this thread, so a slow filesystem never delays a keystroke (A6).
    fn service_call(&mut self, id: u32, call: Call) -> Option<CallResult> {
        let Some(services) = self.hub.services.get().cloned() else {
            return Some(CallResult::Error(CallError::new(ErrorCode::Unsupported)));
        };
        let client = self.client;
        let outbox = self.outbox.clone();
        let ok = |result: Result<(), CallError>| match result {
            Ok(()) => CallResult::Ok,
            Err(error) => CallResult::Error(error),
        };
        match call {
            Call::GitContextWatch { id: watch, revision, source, pinned_roots } => {
                background(move || {
                    services.watch_context(client, watch, revision, source, pinned_roots);
                    outbox.reply(id, CallResult::Ok);
                });
                None
            }
            Call::GitContextRefresh { id: watch } => {
                background(move || {
                    services.refresh_context(client, watch);
                    outbox.reply(id, CallResult::Ok);
                });
                None
            }
            Call::GitContextUnwatch { id: watch } => {
                services.unwatch_context(client, watch);
                Some(CallResult::Ok)
            }
            Call::GitWatch { root } => {
                background(move || {
                    services.watch_root(client, root.as_path());
                    outbox.reply(id, CallResult::Ok);
                });
                None
            }
            Call::GitUnwatch { root } => {
                services.unwatch_root(client, root.as_path());
                Some(CallResult::Ok)
            }
            Call::GitStatus { root } => {
                services.refresh_root(root.as_path());
                Some(CallResult::Ok)
            }
            Call::GitStage { operation_id, root, identity, paths, expected } => {
                Some(self.stage(true, operation_id, root, identity, paths, expected))
            }
            Call::GitUnstage { operation_id, root, identity, paths, expected } => {
                Some(self.stage(false, operation_id, root, identity, paths, expected))
            }
            Call::GitCommit { operation_id, root, identity, message, expected_head, expected_index } => {
                if let Err(error) = services.own_operation(client, &operation_id) {
                    return Some(CallResult::Error(error));
                }
                let request = CommitRequest {
                    operation_id: operation_id.clone(),
                    root: root.0,
                    identity,
                    message,
                    expected_head,
                    expected_index,
                };
                Some(match services.git.commit(request) {
                    Ok(()) => CallResult::Accepted { operation_id },
                    Err(error) => {
                        services.disown_operation(&operation_id);
                        CallResult::Error(error)
                    }
                })
            }
            Call::GitOperationOutcome { operation_id } => Some(match services.outcome(&operation_id) {
                Ok(operation) => CallResult::GitOperation(operation),
                Err(error) => CallResult::Error(error),
            }),

            Call::DirectoryList { root, path, request, continuation } => {
                background(move || {
                    let listing =
                        services.documents.list_directory(root.as_path(), path.as_path(), request, continuation.as_deref());
                    outbox.reply(id, CallResult::Directory(listing));
                });
                None
            }
            Call::DirectoryWatch { root, path } => {
                let notify = outbox.clone();
                let (changed_root, changed_path) = (root.clone(), path.clone());
                Some(ok(services.documents.watch_directory(
                    client,
                    root.as_path(),
                    path.as_path(),
                    Arc::new(move || {
                        notify.update(Update::DirectoryChanged { root: changed_root.clone(), path: changed_path.clone() })
                    }),
                )))
            }
            Call::DirectoryUnwatch { root, path } => {
                services.documents.unwatch_directory(client, root.as_path(), path.as_path());
                Some(CallResult::Ok)
            }
            Call::DocumentOpen { document, source, language } => {
                Some(ok(services.documents.open(DocKey { client, document }, source, language)))
            }
            Call::DocumentClose { document } => {
                services.documents.close(DocKey { client, document });
                Some(CallResult::Ok)
            }
            Call::DocumentRefresh { document } => {
                services.documents.refresh(DocKey { client, document });
                Some(CallResult::Ok)
            }

            Call::DaemonSettings => Some(match crate::settings::snapshot(&self.hub) {
                Ok(snapshot) => CallResult::DaemonSettings(snapshot),
                Err(error) => CallResult::Error(error),
            }),
            Call::ConfigureDaemon { expected_revision, patch } => {
                Some(match crate::settings::configure(&self.hub, &expected_revision, patch) {
                    Ok(snapshot) => CallResult::DaemonSettings(snapshot),
                    Err(error) => CallResult::Error(error),
                })
            }
            _ => Some(CallResult::Error(CallError::new(ErrorCode::Unsupported))),
        }
    }

    fn stage(
        &mut self,
        stage: bool,
        operation_id: String,
        root: WirePath,
        identity: String,
        paths: Vec<WirePath>,
        expected: GitStageExpectation,
    ) -> CallResult {
        let services = self.hub.services.get().expect("checked by the caller").clone();
        let expected = match expected {
            GitStageExpectation::Status { revision } => Expected::StatusRevision(revision),
            // Pressed in a diff tab: what is staged is what that revision of
            // the document showed, or nothing (G4).
            GitStageExpectation::Document { document, revision } => {
                match services.documents.captured(DocKey { client: self.client, document }, revision) {
                    Some(captured) => match reviewed_document(&captured, stage, &root, &identity, &paths) {
                        Ok(expected) => expected,
                        Err(error) => return CallResult::Error(error),
                    },
                    None => return CallResult::Error(CallError::new(ErrorCode::Stale)),
                }
            }
            GitStageExpectation::Unknown => return CallResult::Error(CallError::new(ErrorCode::Unsupported)),
        };
        if let Err(error) = services.own_operation(self.client, &operation_id) {
            return CallResult::Error(error);
        }
        let request = StageRequest {
            operation_id: operation_id.clone(),
            root: root.0,
            identity,
            paths: paths.into_iter().map(PathBuf::from).collect(),
            expected,
        };
        let accepted = if stage { services.git.stage(request) } else { services.git.unstage(request) };
        match accepted {
            Ok(()) => CallResult::Accepted { operation_id },
            Err(error) => {
                services.disown_operation(&operation_id);
                CallResult::Error(error)
            }
        }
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
        pump::pump_once(&self.hub);

        // A fresh tracker means the reply is a full screen, which is what
        // attaching is: the client has nothing, so patching is not on offer.
        let mut tracker = ScreenTracker::new(self.scroll_allowed).with_links(self.links_allowed);
        let incarnation = entry.incarnation();
        let delta = tracker
            .delta(session, incarnation, &entry.screen())
            .expect("a fresh tracker always yields a full screen");
        let generation = entry.generation();
        self.attachments.insert(
            session,
            Attachment {
                entry: entry.clone(),
                tracker,
                interval: Duration::from_millis(interval_ms.unwrap_or(0) as u64),
                last_sent: Instant::now(),
                seen_generation: Some(generation),
                incarnation,
                observer,
            },
        );
        if !observer {
            // Somebody shows it now: the list's "not open" mark may change.
            self.hub.changed(&entry);
        }
        Ok(CallResult::Screen { screen: delta })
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

fn background(job: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().name("call".into()).spawn(job).expect("worker thread");
}

// A document id is authority only for its own root, path and diff side.
fn reviewed_document(
    captured: &molf_documents::Captured,
    stage: bool,
    root: &WirePath,
    identity: &str,
    paths: &[WirePath],
) -> Result<Expected, CallError> {
    let side = if stage { molf_proto::DiffSide::Changes } else { molf_proto::DiffSide::Staged };
    let Some(base) = &captured.base else { return Err(CallError::new(ErrorCode::Unsupported)); };
    if root.as_path() != captured.root || captured.side != Some(side) || identity != base.identity
        || paths.len() != captured.reviewed.len()
        || paths.iter().zip(&captured.reviewed).any(|(path, (reviewed, _))| path.as_path() != reviewed)
    {
        return Err(CallError::new(ErrorCode::Stale));
    }
    if captured.reviewed.is_empty() || captured.reviewed.iter().any(|(_, version)| version.is_empty()) {
        return Err(CallError::new(ErrorCode::Unsupported));
    }
    Ok(Expected::Document { paths: captured.reviewed.clone(), index_version: base.index_version.clone(), head: base.head.clone() })
}

#[cfg(test)]
mod document_mutation_tests {
    use super::*;

    #[test]
    fn reviewed_document_binds_root_path_side_and_raw_index_content() {
        let mut captured = molf_documents::Captured {
            base: Some(molf_git::ReviewBase { identity: "repo-id".into(), index_version: "index-version".into(), head: None }),
            reviewed: vec![("file".into(), "sha256:index".into())],
            root: "/repo".into(), path: "file".into(), orig_path: None,
            side: Some(molf_proto::DiffSide::Staged),
            worktree_version: String::new(), index_content_version: "sha256:index".into(),
            old_version: "head-blob".into(), new_version: "index-blob".into(),
        };
        let root = WirePath::new("/repo");
        let paths = [WirePath::new("file")];
        assert_eq!(reviewed_document(&captured, false, &root, "repo-id", &paths).unwrap(),
            Expected::Document { paths: vec![("file".into(), "sha256:index".into())], index_version: "index-version".into(), head: None });
        assert!(reviewed_document(&captured, true, &root, "repo-id", &paths).is_err());
        assert!(reviewed_document(&captured, false, &root, "replacement", &paths).is_err());
        assert!(reviewed_document(&captured, false, &WirePath::new("/other"), "repo-id", &paths).is_err());
        assert!(reviewed_document(&captured, false, &root, "repo-id", &[WirePath::new("other")]).is_err());
        assert!(reviewed_document(&captured, false, &root, "repo-id", &[]).is_err());
        captured.side = Some(molf_proto::DiffSide::Changes);
        captured.worktree_version = "sha256:working".into();
        captured.reviewed[0].1 = "sha256:working".into();
        assert_eq!(reviewed_document(&captured, true, &root, "repo-id", &paths).unwrap(),
            Expected::Document { paths: vec![("file".into(), "sha256:working".into())], index_version: "index-version".into(), head: None });
    }
}
