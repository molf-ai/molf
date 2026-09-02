//! The client half: a connection, and sessions that look local but are not.
//!
//! [`RemoteSession`] is deliberately shaped like `molf_session::Session` —
//! `write`, `frame`, `resize`, `meta`, `foreground`, `is_alive`, `kill`. That
//! is what lets the window from `research/assembly` come across almost
//! unchanged: the assembly proved a workspace on top of that surface, and
//! swapping what is behind it is the whole experiment.
//!
//! What a session here does not have is an engine. `frame()` reads a copy the
//! daemon patched; scrolling is a call, because history is pages of memory on
//! the other machine and a copy of a picture has nothing to scroll through.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{Receiver, Sender, SyncSender, TryRecvError, channel, sync_channel},
    },
    time::Duration,
};

use molf_proto::{
    Call, CallResult, ClientMessage, Encoding, Input, ProtocolError, Request, Screen,
    ScreenReplica, ScrollTo, Scrollbar, ServerHello, ServerMessage, SessionId, SessionInfo, Spawn,
    Update,
};

#[derive(Default)]
pub struct Traffic {
    pub sent: AtomicU64,
    pub received: AtomicU64,
    pub messages: AtomicU64,
}

/// Owns the socket. Everything that talks to the daemon goes through one of
/// these, and there is one per window process.
pub struct Client {
    pub hello: ServerHello,
    pub traffic: Arc<Traffic>,
    outgoing: Mutex<Sender<ClientMessage>>,
    pending: Arc<Mutex<HashMap<u32, SyncSender<CallResult>>>>,
    next_id: AtomicU32,
    alive: Arc<AtomicBool>,
}

impl Client {
    /// Connects, starting a daemon out of this executable if none answers.
    /// Returns the client and the stream of everything nobody asked for.
    pub fn open(encoding: Encoding) -> Result<(Arc<Self>, Receiver<Update>), ProtocolError> {
        let (framed, hello, _) = molf_daemon::lifecycle::connect_or_start(encoding)?;
        Self::from_connection(framed, hello)
    }

    /// Connects to a daemon at a given path, without starting one. Tests use
    /// it; the product uses [`Client::open`].
    pub fn open_at(
        path: &std::path::Path,
        encoding: Encoding,
    ) -> Result<(Arc<Self>, Receiver<Update>), ProtocolError> {
        let (framed, hello) = molf_daemon::lifecycle::connect_at(path, encoding)?;
        Self::from_connection(framed, hello)
    }

    fn from_connection(
        mut framed: molf_proto::Framed<std::os::unix::net::UnixStream>,
        hello: ServerMessage,
    ) -> Result<(Arc<Self>, Receiver<Update>), ProtocolError> {
        let ServerMessage::Hello(hello) = hello else {
            return Err(ProtocolError::Handshake("first message was not a hello".into()));
        };
        framed
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(2)))
            .map_err(|e| ProtocolError::Io(e.to_string()))?;

        let (out_tx, out_rx) = channel::<ClientMessage>();
        let (update_tx, update_rx) = channel::<Update>();
        let traffic = Arc::new(Traffic::default());
        let pending: Arc<Mutex<HashMap<u32, SyncSender<CallResult>>>> = Default::default();
        let alive = Arc::new(AtomicBool::new(true));

        let counters = traffic.clone();
        let routes = pending.clone();
        let running = alive.clone();
        std::thread::spawn(move || {
            loop {
                // Outgoing first: a keystroke queued behind a screen update is
                // a keystroke the user feels.
                loop {
                    match out_rx.try_recv() {
                        Ok(message) => {
                            if framed.send(&message).is_err() {
                                running.store(false, Ordering::Release);
                                return;
                            }
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            running.store(false, Ordering::Release);
                            return;
                        }
                    }
                }
                match framed.recv::<ServerMessage>() {
                    Ok(Some(ServerMessage::Reply(reply))) => {
                        // A caller that gave up is normal, so a missing route
                        // is not an error.
                        if let Some(slot) = routes.lock().unwrap().remove(&reply.id) {
                            let _ = slot.try_send(reply.result);
                        }
                    }
                    Ok(Some(ServerMessage::Update(update))) => {
                        if update_tx.send(update).is_err() {
                            running.store(false, Ordering::Release);
                            return;
                        }
                    }
                    Ok(Some(_)) | Ok(None) => {}
                    Err(ProtocolError::WouldBlock) => {}
                    Err(_) => {
                        running.store(false, Ordering::Release);
                        return;
                    }
                }
                counters.sent.store(framed.sent, Ordering::Relaxed);
                counters.received.store(framed.received, Ordering::Relaxed);
                counters.messages.fetch_add(1, Ordering::Relaxed);
            }
        });

        let client = Arc::new(Self {
            hello,
            traffic,
            outgoing: Mutex::new(out_tx),
            pending,
            next_id: AtomicU32::new(1),
            alive,
        });
        Ok((client, update_rx))
    }

    pub fn is_connected(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn can(&self, capability: &str) -> bool {
        self.hello.capabilities.iter().any(|c| c == capability)
    }

    /// A call with an answer. Blocking, and that is a deliberate choice for a
    /// local socket: the reply comes back in well under a millisecond, and
    /// making every call asynchronous would have rewritten the workspace this
    /// spike exists to carry across unchanged. Over a network it becomes the
    /// wrong choice and the timeout is what keeps it from being fatal.
    pub fn call(&self, call: Call) -> CallResult {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = sync_channel(1);
        self.pending.lock().unwrap().insert(id, tx);
        if self.outgoing.lock().unwrap().send(ClientMessage::Request(Request { id, call })).is_err()
        {
            self.pending.lock().unwrap().remove(&id);
            return CallResult::Error {
                code: molf_proto::ErrorCode::Failed,
                message: "not connected".into(),
            };
        }
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(result) => result,
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                CallResult::Error {
                    code: molf_proto::ErrorCode::Failed,
                    message: "the daemon did not answer".into(),
                }
            }
        }
    }

    /// Fire and forget. Used for keystrokes, which have no useful answer and
    /// would otherwise put a pending entry on every character typed.
    pub fn tell(&self, message: ClientMessage) {
        let _ = self.outgoing.lock().unwrap().send(message);
    }
}

/// What the engine used to tell the workspace. Same shape as
/// `molf_session::Event` so the assembly's handling comes across unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Output,
    Title(String),
    Pwd(Option<PathBuf>),
    Bell,
    Exited(i32),
}

#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub title: String,
    pub pwd: Option<PathBuf>,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreground {
    pub comm: String,
}

/// How to start one. Mirrors `molf_session::Launch` minus the things a client
/// has no business choosing on someone else's machine: the environment is the
/// daemon's, and so is the shell.
#[derive(Debug, Clone)]
pub struct Launch {
    pub cwd: PathBuf,
    pub program: Option<String>,
    pub args: Vec<String>,
    pub cols: u16,
    pub rows: u16,
    pub scrollback: usize,
    pub colors: Option<(u32, u32)>,
}

impl Launch {
    pub fn shell(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            scrollback: 10_000,
            colors: None,
        }
    }
}

struct Inner {
    replica: ScreenReplica,
    info: SessionInfo,
    desynced: bool,
}

/// A session on the daemon, with the surface of a local one.
pub struct RemoteSession {
    pub id: SessionId,
    client: Arc<Client>,
    inner: Mutex<Inner>,
}

impl RemoteSession {
    pub fn spawn(client: Arc<Client>, launch: Launch, name: Option<String>) -> std::io::Result<Self> {
        let result = client.call(Call::Spawn(Spawn {
            cwd: launch.cwd.to_string_lossy().into_owned(),
            program: launch.program,
            args: launch.args,
            cols: launch.cols,
            rows: launch.rows,
            scrollback: Some(launch.scrollback as u32),
            colors: launch.colors.map(|(fg, bg)| vec![fg, bg]),
            name,
        }));
        match result {
            CallResult::Spawned { session } => Ok(Self::adopt(client, session)),
            CallResult::Error { message, .. } => {
                Err(std::io::Error::other(message))
            }
            other => Err(std::io::Error::other(format!("unexpected reply: {other:?}"))),
        }
    }

    /// Takes over a session that was already running when this window opened.
    /// The difference between this and `spawn` is the whole reason a daemon
    /// exists.
    pub fn adopt(client: Arc<Client>, info: SessionInfo) -> Self {
        Self {
            id: info.id,
            client,
            inner: Mutex::new(Inner {
                replica: ScreenReplica::default(),
                info,
                desynced: true,
            }),
        }
    }

    /// Subscribes to the screen. The reply is the whole picture, which is what
    /// attaching is: the client has nothing, so patching it is not on offer.
    pub fn attach(&self, cols: u16, rows: u16, interval_ms: Option<u32>) {
        let result =
            self.client.call(Call::Attach { session: self.id, cols, rows, interval_ms });
        if let CallResult::Screen { screen } = result {
            let mut inner = self.inner.lock().unwrap();
            inner.replica = ScreenReplica::default();
            inner.replica.apply(&screen);
            inner.desynced = false;
        }
    }

    pub fn detach(&self) {
        self.client.call(Call::Detach { session: self.id });
    }

    pub fn write(&self, bytes: &[u8]) {
        self.client
            .tell(ClientMessage::Input(Input { session: self.id, data: bytes.to_vec() }));
    }

    pub fn frame(&self) -> Screen {
        self.inner.lock().unwrap().replica.screen.clone()
    }

    pub fn scrollbar(&self) -> Scrollbar {
        self.inner.lock().unwrap().replica.screen.scrollback
    }

    /// Moving through history is a call, not a local act. The window has a
    /// picture, not the pages behind it.
    pub fn scroll(&self, to: ScrollTo) {
        self.client.call(Call::Scroll { session: self.id, to });
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        {
            let mut inner = self.inner.lock().unwrap();
            if (inner.info.cols, inner.info.rows) == (cols, rows) {
                return;
            }
            inner.info.cols = cols;
            inner.info.rows = rows;
            // Geometry moved, so what is held is not patchable any more.
            inner.desynced = true;
        }
        self.client.call(Call::Resize { session: self.id, cols, rows });
        self.attach(cols, rows, None);
    }

    pub fn size(&self) -> (u16, u16) {
        let inner = self.inner.lock().unwrap();
        (inner.info.cols, inner.info.rows)
    }

    pub fn is_alive(&self) -> bool {
        self.inner.lock().unwrap().info.alive
    }

    pub fn kill(&self) {
        self.client.call(Call::Kill { session: self.id });
        self.inner.lock().unwrap().info.alive = false;
    }

    pub fn set_colors(&self, fg: u32, bg: u32) {
        self.client.call(Call::SetColors { session: self.id, fg, bg });
    }

    pub fn rename(&self, name: &str) {
        self.client.call(Call::Rename { session: self.id, name: name.to_string() });
    }

    pub fn meta(&self) -> Meta {
        let inner = self.inner.lock().unwrap();
        Meta {
            title: inner.info.title.clone(),
            pwd: Some(PathBuf::from(&inner.info.cwd)).filter(|p| !p.as_os_str().is_empty()),
            bytes: inner.info.bytes,
        }
    }

    pub fn foreground(&self) -> Option<Foreground> {
        let inner = self.inner.lock().unwrap();
        inner.info.foreground.clone().map(|comm| Foreground { comm })
    }

    /// What the kernel says the foreground process's folder is, read on the
    /// daemon's machine. The fallback when the shell has no OSC 7 integration.
    pub fn foreground_cwd(&self) -> Option<PathBuf> {
        self.inner.lock().unwrap().info.foreground_cwd.clone().map(PathBuf::from)
    }

    pub fn cwd(&self) -> PathBuf {
        PathBuf::from(&self.inner.lock().unwrap().info.cwd)
    }

    pub fn info(&self) -> SessionInfo {
        self.inner.lock().unwrap().info.clone()
    }

    /// Folds one screen update in. `false` means the copy fell out of step and
    /// the caller must attach again — never that it should guess.
    pub fn apply_screen(&self, delta: &molf_proto::ScreenDelta) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.replica.apply(delta) {
            inner.desynced = false;
            true
        } else {
            inner.desynced = true;
            false
        }
    }

    pub fn apply_info(&self, info: SessionInfo) {
        self.inner.lock().unwrap().info = info;
    }

    pub fn set_exited(&self, _code: i32) {
        self.inner.lock().unwrap().info.alive = false;
    }

    pub fn set_title(&self, title: String) {
        self.inner.lock().unwrap().info.title = title;
    }

    pub fn set_cwd(&self, cwd: String) {
        self.inner.lock().unwrap().info.cwd = cwd;
    }

    pub fn is_desynced(&self) -> bool {
        self.inner.lock().unwrap().desynced
    }
}
