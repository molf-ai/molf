//! Accepting clients and serving them.
//!
//! One thread per connection, blocking, with a read timeout that doubles as
//! the frame clock. Two threads and a lock over the socket would be the
//! obvious shape and it is worse: the reader would hold the lock while
//! blocking, and splitting a WebSocket in half is not a thing you get to do.

use std::{
    collections::HashMap,
    io::Write,
    os::unix::net::{UnixListener, UnixStream},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use molf_proto::{
    Call, CallResult, ClientMessage, Encoding, ErrorCode, Framed, ProtocolError, Reply,
    ScreenTracker, ServerHello, ServerMessage, SessionId, Update,
};

use crate::registry::Registry;

/// One session watched by one client, at the pace that client asked for.
struct Attachment {
    tracker: ScreenTracker,
    interval: Duration,
    last_sent: Instant,
}

/// What this build actually implements, which is not the same as the
/// vocabulary the protocol crate defines. `scrollback.range` is missing on
/// purpose: the engine binding in this spike exposes the viewport and not the
/// history, and a capability list is exactly where that belongs. A client
/// reads the list and greys out scrolling rather than calling and failing.
pub const SERVED: &[&str] = &[
    "session.spawn",
    "session.attach",
    "session.input",
    "session.resize",
    "session.kill",
    "screen.delta",
    "screen.scroll",
    "session.scroll",
    "session.colors",
    "daemon.shutdown",
    "plugin.lab",
];

/// How often a connection looks for changed screens. Sixteen milliseconds is
/// one frame at sixty hertz: sending faster than the client can draw is paying
/// for pictures nobody sees, and paneflow batches repaints on four for the
/// same reason.
const TICK: Duration = Duration::from_millis(16);

pub fn serve(listener: UnixListener, registry: Arc<Registry>) {
    let plugins = crate::plugins::start(registry.clone());
    let mut next_owner = 0;
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        // Counted here and not inside the thread. Between accepting and the
        // thread getting scheduled there was a window where a connected
        // client counted as zero, and a daemon with no sessions used it to
        // decide nobody wanted it and leave. The window that had just
        // connected then talked to a corpse.
        next_owner += 1;
        let owner = next_owner;
        let plugins = plugins.clone();
        registry.clients.fetch_add(1, Ordering::AcqRel);
        registry.ever_had_client.store(true, Ordering::Release);
        let registry = registry.clone();
        std::thread::spawn(move || {
            if let Err(error) = connection(stream, &registry, &plugins, owner) {
                if !matches!(error, ProtocolError::Closed) {
                    eprintln!("connection ended: {error}");
                }
            }
            if let Some(lab) = &plugins { lab.lock().unwrap().close_owner(owner); }
            registry.clients.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

/// Picks the encoding out of the WebSocket handshake.
///
/// The version travels in the same string, so a peer speaking a protocol this
/// build cannot read is refused by the handshake itself rather than by the
/// first message it sends.
struct Negotiate {
    chosen: Arc<std::sync::Mutex<Option<Encoding>>>,
}

impl tungstenite::handshake::server::Callback for Negotiate {
    fn on_request(
        self,
        request: &tungstenite::handshake::server::Request,
        mut response: tungstenite::handshake::server::Response,
    ) -> Result<
        tungstenite::handshake::server::Response,
        tungstenite::handshake::server::ErrorResponse,
    > {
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
        response.headers_mut().insert(
            "sec-websocket-protocol",
            molf_proto::subprotocol(encoding).parse().expect("ascii"),
        );
        Ok(response)
    }
}

fn connection(stream: UnixStream, registry: &Arc<Registry>, plugins: &crate::plugins::Shared, owner: u64) -> Result<(), ProtocolError> {
    let chosen = Arc::new(std::sync::Mutex::new(None));
    let socket = tungstenite::accept_hdr(stream, Negotiate { chosen: chosen.clone() })
        .map_err(|e| ProtocolError::Handshake(e.to_string()))?;
    let encoding = chosen.lock().unwrap().expect("set by the handshake callback");
    let mut framed = Framed::new(socket, encoding);
    framed
        .get_mut()
        .set_read_timeout(Some(TICK))
        .map_err(|e| ProtocolError::Io(e.to_string()))?;

    framed.send(&ServerMessage::Hello(ServerHello {
        protocol: molf_proto::PROTOCOL,
        daemon: format!("molfd/{}", env!("CARGO_PKG_VERSION")),
        capabilities: SERVED.iter().map(|s| s.to_string()).collect(),
        uptime_secs: registry.started.elapsed().as_secs(),
    }))?;

    let mut attachments: HashMap<SessionId, Attachment> = HashMap::new();
    let mut seen_generation: HashMap<SessionId, u64> = HashMap::new();
    let mut event_cursor = registry.event_cursor();
    // Until the client says what it understands, assume the least. A hello
    // that never arrives leaves it on the safe side rather than the cheap one.
    let mut scroll_allowed = false;

    loop {
        match framed.recv::<ClientMessage>() {
            Ok(Some(message)) => handle(
                message,
                registry,
                &mut framed,
                &mut attachments,
                &mut seen_generation,
                &mut scroll_allowed,
                plugins, owner,
            )?,
            Ok(None) => {}
            Err(ProtocolError::WouldBlock) => {}
            Err(ProtocolError::Closed) => return Ok(()),
            Err(other) => return Err(other),
        }

        // Screens that moved since this connection last looked, no faster
        // than this client asked to be told.
        let now = Instant::now();
        for (id, attachment) in attachments.iter_mut() {
            let Some(entry) = registry.get(*id) else { continue };
            if now.duration_since(attachment.last_sent) < attachment.interval {
                continue;
            }
            let generation = entry.generation();
            if seen_generation.get(id) == Some(&generation) {
                continue;
            }
            seen_generation.insert(*id, generation);
            if let Some(delta) = attachment.tracker.delta(*id, &entry.screen()) {
                attachment.last_sent = now;
                framed.send(&ServerMessage::Update(Update::Screen { delta }))?;
            }
        }

        let (next, updates) = registry.events_since(event_cursor);
        event_cursor = next;
        for update in updates {
            framed.send(&ServerMessage::Update(update))?;
        }
    }
}

fn handle(
    message: ClientMessage,
    registry: &Arc<Registry>,
    framed: &mut Framed<UnixStream>,
    attachments: &mut HashMap<SessionId, Attachment>,
    seen_generation: &mut HashMap<SessionId, u64>,
    scroll_allowed: &mut bool,
    plugins: &crate::plugins::Shared, owner: u64,
) -> Result<(), ProtocolError> {
    match message {
        // A client one version ahead of us. Dropping the message is the
        // contract; dropping the connection would make every upgrade a
        // flag day.
        ClientMessage::Unknown => Ok(()),
        ClientMessage::Hello(hello) => {
            *scroll_allowed = hello.capabilities.iter().any(|c| c == "screen.scroll");
            Ok(())
        }
        ClientMessage::Input(input) => {
            if let Some(entry) = registry.get(input.session) {
                entry.session.write(&input.data);
            }
            Ok(())
        }
        ClientMessage::Request(request) => {
            let result = match request.call {
                Call::Plugin { request } => crate::plugins::call(plugins, owner, request),
                other => call(other, registry, attachments, seen_generation, *scroll_allowed),
            };
            framed.send(&ServerMessage::Reply(Reply { id: request.id, result }))
        }
    }
}

fn call(
    call: Call,
    registry: &Arc<Registry>,
    attachments: &mut HashMap<SessionId, Attachment>,
    seen_generation: &mut HashMap<SessionId, u64>,
    scroll_allowed: bool,
) -> CallResult {
    match call {
        Call::Plugin { .. } | Call::Unknown => CallResult::Error {
            code: ErrorCode::Unsupported,
            message: "unknown call".into(),
        },
        Call::ListSessions => CallResult::Sessions { sessions: registry.list() },
        Call::Spawn(spawn) => {
            match registry.spawn(
                spawn.cwd.into(),
                spawn.program,
                spawn.args,
                spawn.cols,
                spawn.rows,
                spawn.name,
                spawn.scrollback,
                spawn.colors.and_then(|c| match c.as_slice() {
                    [fg, bg] => Some((*fg, *bg)),
                    _ => None,
                }),
            ) {
                Ok(entry) => CallResult::Spawned { session: entry.info() },
                Err(error) => {
                    CallResult::Error { code: ErrorCode::Failed, message: error.to_string() }
                }
            }
        }
        Call::Attach { session, cols, rows, interval_ms } => {
            let Some(entry) = registry.get(session) else { return missing() };
            entry.session.resize(cols, rows);
            // A fresh tracker means the reply is a full screen, which is what
            // attaching is: the client has nothing, so patching it is not on
            // the table.
            let mut tracker = ScreenTracker::new(scroll_allowed);
            registry.pump();
            let screen = entry.screen();
            let delta = tracker
                .delta(session, &screen)
                .unwrap_or_else(|| unreachable!("a fresh tracker always yields a full screen"));
            seen_generation.insert(session, entry.generation());
            attachments.insert(
                session,
                Attachment {
                    tracker,
                    interval: Duration::from_millis(interval_ms.unwrap_or(0) as u64),
                    last_sent: Instant::now(),
                },
            );
            CallResult::Screen { screen: delta }
        }
        Call::Detach { session } => {
            attachments.remove(&session);
            seen_generation.remove(&session);
            CallResult::Ok
        }
        Call::Resize { session, cols, rows } => {
            let Some(entry) = registry.get(session) else { return missing() };
            entry.session.resize(cols, rows);
            // The geometry moved, so whatever the client holds is not
            // patchable any more. Forgetting it here is what turns the next
            // update into a full screen.
            if let Some(attachment) = attachments.get_mut(&session) {
                attachment.tracker.reset();
            }
            seen_generation.remove(&session);
            CallResult::Ok
        }
        Call::Rename { session, name } => {
            let Some(entry) = registry.get(session) else { return missing() };
            *entry.name.lock().unwrap() = name;
            CallResult::Ok
        }
        Call::Kill { session } => {
            if registry.kill(session) {
                attachments.remove(&session);
                CallResult::Ok
            } else {
                missing()
            }
        }
        Call::Shutdown => {
            eprintln!("shutting down on request");
            // Straight out: the sessions are the point of this process, and
            // anything gentler would be pretending they can be saved.
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                std::process::exit(0);
            });
            CallResult::Ok
        }
        Call::SetColors { session, fg, bg } => {
            let Some(entry) = registry.get(session) else { return missing() };
            entry.set_colors(fg, bg);
            CallResult::Ok
        }
        Call::Scroll { session, to } => {
            let Some(entry) = registry.get(session) else { return missing() };
            entry.scroll(to);
            // Pump right here rather than on the next tick: a wheel that
            // answers in sixteen milliseconds feels like a wheel that is
            // stuck, and this is the one call a person makes with their hand.
            registry.pump();
            CallResult::Ok
        }
    }
}

fn missing() -> CallResult {
    CallResult::Error { code: ErrorCode::NoSuchSession, message: "no such session".into() }
}

/// The clock. Walking the cells happens here, once per session, no matter how
/// many clients are watching.
pub fn pump_forever(registry: Arc<Registry>) {
    let mut idle_ticks = 0u32;
    loop {
        std::thread::sleep(TICK);
        registry.pump();

        let clients = registry.clients.load(Ordering::Acquire);
        let sessions = registry.count();
        let had_client = registry.ever_had_client.load(Ordering::Acquire);
        // Nothing to keep alive and nobody watching. A daemon that outlives
        // its purpose is a process the user did not ask for.
        if had_client && clients == 0 && sessions == 0 {
            idle_ticks += 1;
            // Ten seconds, not one. A second was enough for a script to start
            // a client into the gap and find nothing there, and a daemon that
            // lingers a little costs one idle process.
            if idle_ticks > 600 {
                let _ = std::io::stderr().flush();
                std::process::exit(0);
            }
        } else {
            idle_ticks = 0;
        }
    }
}
