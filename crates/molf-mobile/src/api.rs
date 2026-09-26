//! What Kotlin sees of the core (MB1): one `Core`, its hosts and their
//! sessions as records, and two callback interfaces — where the state is
//! kept and who is told when something changed.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use molf_client::Client;
use molf_proto::{AgentState, Call, CallResult, Cursor, CursorShape, InputEvent, KeyAction, KeyInput, Lifecycle, ScrollTo, SessionId};
use molf_tls::{Fingerprint, Identity, PairingLink};

use crate::{
    host::{HostLink, connect_first},
    store::{Storage, Stored, StoredHost},
};

/// Told on the core's threads; the interface hops to its own.
#[uniffi::export(with_foreign)]
pub trait Listener: Send + Sync {
    /// A host appeared, went, or changed state or counts.
    fn hosts_changed(&self);
    /// The list of this host's sessions changed.
    fn sessions_changed(&self, host: String);
    /// The screen of a showing changed: `screen()` has a new picture.
    fn screen_changed(&self, host: String, session: u64);
    /// The host's extra key rows arrived or changed (MB6).
    fn settings_changed(&self, host: String);
    /// Something did not happen, as a code (D91): `input_rejected`,
    /// `no_such_session`; the interface finds the words.
    fn notice(&self, host: String, code: String);
}

/// One run of cells of a screen row (PR3). `cells`: 0 narrow, 1 wide, 2
/// one cluster, 3 one wide cluster.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SpanSnapshot {
    pub text: String,
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub attrs: u8,
    pub cells: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RowSnapshot {
    pub spans: Vec<SpanSnapshot>,
}

/// `shape`: 0 the interface's own, 1 block, 2 bar, 3 underline.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CursorSnapshot {
    pub col: u16,
    pub row: u16,
    pub shape: u8,
    pub blink: bool,
}

/// The phone's copy of a screen, whole: what the terminal view draws.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScreenSnapshot {
    pub generation: u64,
    pub cols: u16,
    pub rows: Vec<RowSnapshot>,
    pub cursor: Option<CursorSnapshot>,
    pub fg: u32,
    pub bg: u32,
    pub scroll_total: u64,
    pub scroll_offset: u64,
    pub scroll_len: u64,
    /// The program has a mouse mode on: swipes are the program's (D107).
    pub mouse: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExtraKeyInfo {
    pub key: String,
    pub popup: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExtraKeyRow {
    pub keys: Vec<ExtraKeyInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum)]
pub enum HostState {
    #[default]
    Offline,
    Connecting,
    Connected,
}

/// One row of the Computers screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostInfo {
    /// The fingerprint, 64 hex digits: the id everywhere.
    pub id: String,
    pub name: String,
    pub addrs: Vec<String>,
    pub state: HostState,
    pub sessions: u32,
    /// Sessions whose agent waits for an answer and has not been seen.
    pub waiting: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AgentDot {
    Present,
    Working,
    Waiting,
    Done,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AgentRow {
    pub name: String,
    pub state: AgentDot,
    pub seen: bool,
}

/// One row of the Sessions screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionRow {
    pub id: u64,
    pub incarnation: u32,
    pub name: String,
    pub cwd: String,
    pub pinned: bool,
    pub running: bool,
    pub agent: Option<AgentRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
#[uniffi(flat_error)]
pub enum CoreError {
    NotAPairingLink,
    /// No address of the link answered.
    Unreachable,
    /// The daemon refused: the code was used, expired, or wrong.
    PairingRefused,
    Failed,
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::NotAPairingLink => f.write_str("not a pairing link"),
            CoreError::Unreachable => f.write_str("no address answered"),
            CoreError::PairingRefused => f.write_str("the daemon refused the pairing"),
            CoreError::Failed => f.write_str("failed"),
        }
    }
}

impl std::error::Error for CoreError {}

struct Inner {
    storage: Arc<dyn Storage>,
    listener: Arc<dyn Listener>,
    device_name: String,
    stored: Mutex<Stored>,
    links: Mutex<HashMap<Fingerprint, HostLink>>,
    /// Whether the app is in front: hosts are connected only then (MB7).
    active: Mutex<bool>,
}

/// The core. One per process, made by the interface with its storage and
/// its listener.
#[derive(uniffi::Object)]
pub struct Core {
    inner: Arc<Inner>,
}

#[uniffi::export]
impl Core {
    #[uniffi::constructor]
    pub fn new(storage: Arc<dyn Storage>, listener: Arc<dyn Listener>, device_name: String) -> Arc<Self> {
        let stored = Stored::load(storage.as_ref());
        Arc::new(Self {
            inner: Arc::new(Inner {
                storage,
                listener,
                device_name,
                stored: Mutex::new(stored),
                links: Mutex::new(HashMap::new()),
                active: Mutex::new(false),
            }),
        })
    }

    /// The core's diagnostics: logcat on Android, stderr elsewhere.
    pub fn init_logging(&self) {
        init_logging();
    }

    /// The phone's own fingerprint, once it has an identity.
    pub fn fingerprint(&self) -> Option<String> {
        self.inner.stored.lock().unwrap().identity().map(|i| i.fingerprint.to_string())
    }

    pub fn hosts(&self) -> Vec<HostInfo> {
        let stored = self.inner.stored.lock().unwrap();
        let links = self.inner.links.lock().unwrap();
        stored
            .hosts
            .iter()
            .map(|host| {
                let (state, sessions, waiting) = host
                    .fingerprint()
                    .and_then(|fp| links.get(&fp))
                    .map(|link| {
                        let model = link.model.lock().unwrap();
                        let waiting = model
                            .sessions
                            .iter()
                            .filter(|s| s.agent.as_ref().is_some_and(|a| a.state == AgentState::Waiting && !a.seen))
                            .count();
                        (model.state, model.sessions.len(), waiting)
                    })
                    .unwrap_or((HostState::Offline, 0, 0));
                HostInfo {
                    id: host.fingerprint.clone(),
                    name: host.name.clone(),
                    addrs: host.addrs.clone(),
                    state,
                    sessions: sessions as u32,
                    waiting: waiting as u32,
                }
            })
            .collect()
    }

    pub fn sessions(&self, host: String) -> Vec<SessionRow> {
        let Some(fingerprint) = Fingerprint::parse(&host) else { return Vec::new() };
        let links = self.inner.links.lock().unwrap();
        let Some(link) = links.get(&fingerprint) else { return Vec::new() };
        let model = link.model.lock().unwrap();
        model
            .sessions
            .iter()
            .map(|s| SessionRow {
                id: s.id.0,
                incarnation: s.incarnation,
                name: s.name.clone(),
                cwd: s.cwd.display(),
                pinned: s.pinned,
                running: matches!(s.lifecycle, Lifecycle::Running),
                agent: s.agent.as_ref().map(|a| AgentRow {
                    name: a.name.clone(),
                    state: match a.state {
                        AgentState::Present => AgentDot::Present,
                        AgentState::Working => AgentDot::Working,
                        AgentState::Waiting => AgentDot::Waiting,
                        AgentState::Done => AgentDot::Done,
                        AgentState::Unknown => AgentDot::Unknown,
                    },
                    seen: a.seen,
                }),
            })
            .collect()
    }

    /// A pairing link, scanned or pasted (MB4). A known daemon's link only
    /// refreshes its addresses; a new one is paired with the secret and
    /// connected. Blocks for the handshakes: seconds at most.
    pub fn pair(&self, link: String) -> Result<String, CoreError> {
        let link = PairingLink::parse(&link).map_err(|_| CoreError::NotAPairingLink)?;
        let id = link.fingerprint.to_string();
        let known = {
            let mut stored = self.inner.stored.lock().unwrap();
            match stored.hosts.iter_mut().find(|h| h.fingerprint == id) {
                Some(host) => {
                    host.addrs = link.addrs.iter().map(ToString::to_string).collect();
                    if !link.name.is_empty() {
                        host.name = link.name.clone();
                    }
                    stored.save(self.inner.storage.as_ref());
                    true
                }
                None => false,
            }
        };
        if known {
            // New addresses: the connection starts over with them.
            self.disconnect_host(link.fingerprint);
            self.connect_host(link.fingerprint);
            self.inner.listener.hosts_changed();
            return Ok(id);
        }
        let identity = self.identity();
        let config = molf_tls::client_config(&identity, link.fingerprint).map_err(|_| CoreError::Failed)?;
        let name = format!("molf-android/{} {}", env!("CARGO_PKG_VERSION"), self.inner.device_name);
        let (framed, hello) = connect_first(&link.addrs, config, &name).map_err(|_| CoreError::Unreachable)?;
        let client = Client::start(framed, hello, Box::new(|_| {})).map_err(|_| CoreError::Failed)?;
        let paired = client.call_blocking(
            Call::Pair { secret: link.secret.clone(), name: self.inner.device_name.clone() },
            crate::host::CONNECT_TIMEOUT,
        );
        match paired {
            CallResult::Ok => {}
            CallResult::Error(error) => {
                tracing::warn!("pairing refused: {error}");
                return Err(CoreError::PairingRefused);
            }
            _ => return Err(CoreError::Failed),
        }
        drop(client);
        {
            let mut stored = self.inner.stored.lock().unwrap();
            stored.hosts.push(StoredHost {
                fingerprint: id.clone(),
                name: if link.name.is_empty() { id[..8].to_string() } else { link.name.clone() },
                addrs: link.addrs.iter().map(ToString::to_string).collect(),
            });
            stored.save(self.inner.storage.as_ref());
        }
        self.connect_host(link.fingerprint);
        self.inner.listener.hosts_changed();
        Ok(id)
    }

    /// The host leaves the phone; the daemon keeps the device until it is
    /// revoked there (MB4).
    pub fn forget(&self, host: String) {
        let Some(fingerprint) = Fingerprint::parse(&host) else { return };
        self.disconnect_host(fingerprint);
        {
            let mut stored = self.inner.stored.lock().unwrap();
            stored.hosts.retain(|h| h.fingerprint != host);
            stored.save(self.inner.storage.as_ref());
        }
        self.inner.listener.hosts_changed();
    }

    /// The app is in front: every host is connected and kept so.
    pub fn start(&self) {
        *self.inner.active.lock().unwrap() = true;
        let hosts: Vec<Fingerprint> =
            self.inner.stored.lock().unwrap().hosts.iter().filter_map(StoredHost::fingerprint).collect();
        for host in hosts {
            self.connect_host(host);
        }
        self.inner.listener.hosts_changed();
    }

    /// The app went to the background: every connection is closed.
    pub fn stop(&self) {
        *self.inner.active.lock().unwrap() = false;
        let links: Vec<HostLink> = self.inner.links.lock().unwrap().drain().map(|(_, l)| l).collect();
        for link in links {
            link.stop();
        }
        self.inner.listener.hosts_changed();
    }

    // ---------------------------------------------------------------- managing (MB-4)

    /// A new shell in the daemon's home, at this many cells (the phone's
    /// screen). Blocks for the answer; the session's id.
    pub fn spawn(&self, host: String, cols: u16, rows: u16) -> Result<u64, CoreError> {
        let Some(fingerprint) = Fingerprint::parse(&host) else { return Err(CoreError::Failed) };
        let client = {
            let links = self.inner.links.lock().unwrap();
            let Some(link) = links.get(&fingerprint) else { return Err(CoreError::Failed) };
            let client = link.model.lock().unwrap().client.clone();
            client
        };
        let Some(client) = client else { return Err(CoreError::Unreachable) };
        let spawn = molf_proto::Spawn {
            cwd: molf_proto::WirePath::new(std::path::Path::new("~")),
            program: None,
            args: Vec::new(),
            cols,
            rows,
            name: None,
            colors: None,
            palette: None,
        };
        match client.call_blocking(Call::Spawn(spawn), crate::host::CONNECT_TIMEOUT) {
            CallResult::Spawned { session } => Ok(session.id.0),
            CallResult::Error(error) => {
                tracing::warn!("spawn refused: {error}");
                self.inner.listener.notice(host, code_name(&error));
                Err(CoreError::Failed)
            }
            _ => Err(CoreError::Failed),
        }
    }

    /// A name of the person's; `None` puts the automatic one back (P10).
    pub fn rename(&self, host: String, session: u64, name: Option<String>) {
        self.call(&host, Call::Rename { session: SessionId(session), name });
    }

    /// Into the pinned section at its top, or out of it to the end (D115).
    pub fn set_pinned(&self, host: String, session: u64, pinned: bool) {
        let index = if pinned { 0 } else { u32::MAX };
        self.call(&host, Call::ReorderSession { session: SessionId(session), index, pinned });
    }

    /// Ends the process and the session (DM10). The question about a
    /// living agent is the interface's to ask first.
    pub fn stop_session(&self, host: String, session: u64) {
        self.with_link(&host, |link| {
            let (client, incarnation) = {
                let model = link.model.lock().unwrap();
                (model.client.clone(), model.incarnation(SessionId(session)))
            };
            if let (Some(client), Some(incarnation)) = (client, incarnation) {
                client.send(Call::Kill { session: SessionId(session), incarnation, if_idle: false });
            }
        });
    }

    // ---------------------------------------------------------------- screens (MB-3)

    /// Starts showing a session at this many cells; the first screen and
    /// every change after it come as `screen_changed`.
    pub fn attach(&self, host: String, session: u64, cols: u16, rows: u16) {
        self.with_link(&host, |link| link.attach(SessionId(session), cols, rows));
    }

    pub fn detach(&self, host: String, session: u64) {
        self.with_link(&host, |link| {
            let client = {
                let mut model = link.model.lock().unwrap();
                model.showings.remove(&SessionId(session));
                model.client.clone()
            };
            if let Some(client) = client {
                client.send(Call::Detach { session: SessionId(session) });
            }
        });
    }

    /// The showing changed size — rotation, the keyboard, a pinch (MB7):
    /// the pty takes the phone's size (MB3).
    pub fn resize(&self, host: String, session: u64, cols: u16, rows: u16) {
        self.with_link(&host, |link| {
            let client = {
                let mut model = link.model.lock().unwrap();
                let Some(showing) = model.showings.get_mut(&SessionId(session)) else { return };
                if (showing.cols, showing.rows) == (cols, rows) {
                    return;
                }
                showing.cols = cols;
                showing.rows = rows;
                model.client.clone()
            };
            if let Some(client) = client {
                client.send(Call::Resize { session: SessionId(session), cols, rows });
            }
        });
    }

    /// The copy of the screen, whole. `None` before the first screen came.
    pub fn screen(&self, host: String, session: u64) -> Option<ScreenSnapshot> {
        let Some(fingerprint) = Fingerprint::parse(&host) else { return None };
        let links = self.inner.links.lock().unwrap();
        let link = links.get(&fingerprint)?;
        let model = link.model.lock().unwrap();
        let showing = model.showings.get(&SessionId(session))?;
        if showing.replica.generation == 0 {
            return None;
        }
        let screen = &showing.replica.screen;
        Some(ScreenSnapshot {
            generation: showing.replica.generation,
            cols: screen.cols,
            rows: screen
                .rows
                .iter()
                .map(|row| RowSnapshot {
                    spans: row
                        .iter()
                        .map(|span| SpanSnapshot {
                            text: span.text.clone(),
                            fg: span.fg,
                            bg: span.bg,
                            attrs: span.attrs,
                            cells: match span.cells {
                                molf_proto::Cells::Narrow => 0,
                                molf_proto::Cells::Wide => 1,
                                molf_proto::Cells::Cluster { wide: false } => 2,
                                molf_proto::Cells::Cluster { wide: true } => 3,
                            },
                        })
                        .collect(),
                })
                .collect(),
            cursor: match screen.cursor {
                Cursor::Hidden => None,
                Cursor::Shown { at, shape, blink } => Some(CursorSnapshot {
                    col: at.col,
                    row: at.row,
                    shape: match shape {
                        None => 0,
                        Some(CursorShape::Block) => 1,
                        Some(CursorShape::Bar) => 2,
                        Some(CursorShape::Underline) => 3,
                    },
                    blink,
                }),
            },
            fg: screen.fg,
            bg: screen.bg,
            scroll_total: screen.scrollback.total,
            scroll_offset: screen.scrollback.offset,
            scroll_len: screen.scrollback.len,
            mouse: screen.mouse,
        })
    }

    /// A key by the engine's name (`escape`, `up`, `f1`, or a character),
    /// with modifier bits: 1 shift, 2 ctrl, 4 alt. `text` is what the key
    /// would type, if anything.
    pub fn key(&self, host: String, session: u64, key: String, mods: u8, text: Option<String>) {
        self.input(&host, session, InputEvent::Key(KeyInput { key, mods, text, action: KeyAction::Press }));
    }

    /// Committed text from the keyboard, straight to the pty (MB6).
    pub fn text(&self, host: String, session: u64, text: String) {
        self.input(&host, session, InputEvent::Text { text });
    }

    /// The text line, or the clipboard: one indivisible paste (PR5).
    pub fn paste(&self, host: String, session: u64, text: String) {
        self.input(&host, session, InputEvent::Paste { data: text.into_bytes() });
    }

    /// The history by this many rows, negative for up; the program's own
    /// wheel when it has the mouse (D107).
    pub fn scroll(&self, host: String, session: u64, rows: i32) {
        self.with_link(&host, |link| {
            let client = link.model.lock().unwrap().client.clone();
            if let Some(client) = client {
                client.send(Call::Scroll { session: SessionId(session), to: ScrollTo::By { rows } });
            }
        });
    }

    /// The person looked at this session (P36).
    pub fn mark_seen(&self, host: String, session: u64) {
        self.with_link(&host, |link| {
            let client = link.model.lock().unwrap().client.clone();
            if let Some(client) = client {
                client.send(Call::MarkSeen { session: SessionId(session) });
            }
        });
    }

    /// The host's extra key rows (MB6), or `None` until the daemon sent
    /// them: then the interface shows its default.
    pub fn extra_keys(&self, host: String) -> Option<Vec<ExtraKeyRow>> {
        let fingerprint = Fingerprint::parse(&host)?;
        let links = self.inner.links.lock().unwrap();
        let link = links.get(&fingerprint)?;
        let model = link.model.lock().unwrap();
        model.extra_keys.as_ref().map(|rows| {
            rows.iter()
                .map(|row| ExtraKeyRow {
                    keys: row.iter().map(|k| ExtraKeyInfo { key: k.key.clone(), popup: k.popup.clone() }).collect(),
                })
                .collect()
        })
    }
}

impl Core {
    /// A call whose refusal is a notice; its success needs no answer.
    fn call(&self, host: &str, call: Call) {
        let listener = self.inner.listener.clone();
        let host_id = host.to_string();
        self.with_link(host, |link| {
            let client = link.model.lock().unwrap().client.clone();
            if let Some(client) = client {
                client.request_with(call, move |result| {
                    if let CallResult::Error(error) = result {
                        tracing::warn!("refused: {error}");
                        listener.notice(host_id, code_name(&error));
                    }
                });
            }
        });
    }

    fn with_link(&self, host: &str, f: impl FnOnce(&HostLink)) {
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        let links = self.inner.links.lock().unwrap();
        if let Some(link) = links.get(&fingerprint) {
            f(link);
        }
    }

    fn input(&self, host: &str, session: u64, event: InputEvent) {
        self.with_link(host, |link| {
            let (client, incarnation) = {
                let model = link.model.lock().unwrap();
                (model.client.clone(), model.incarnation(SessionId(session)))
            };
            if let (Some(client), Some(incarnation)) = (client, incarnation) {
                client.input(SessionId(session), incarnation, event);
            }
        });
    }

    /// The phone's identity, made at the first pairing (D126).
    fn identity(&self) -> Identity {
        let mut stored = self.inner.stored.lock().unwrap();
        if let Some(identity) = stored.identity() {
            return identity;
        }
        let identity = Identity::generate(&self.inner.device_name);
        stored.identity = Some((identity.key_pem().to_string(), identity.certificate_pem().to_string()));
        stored.save(self.inner.storage.as_ref());
        identity
    }

    fn connect_host(&self, fingerprint: Fingerprint) {
        if !*self.inner.active.lock().unwrap() {
            return;
        }
        let mut links = self.inner.links.lock().unwrap();
        if links.contains_key(&fingerprint) {
            return;
        }
        let addrs: Vec<SocketAddr> = {
            let stored = self.inner.stored.lock().unwrap();
            let Some(host) = stored.hosts.iter().find(|h| h.fingerprint() == Some(fingerprint)) else { return };
            host.addrs.iter().filter_map(|a| a.parse().ok()).collect()
        };
        let identity = self.identity();
        links.insert(
            fingerprint,
            HostLink::start(fingerprint, addrs, identity, self.inner.listener.clone(), self.inner.device_name.clone()),
        );
    }

    fn disconnect_host(&self, fingerprint: Fingerprint) {
        let link = self.inner.links.lock().unwrap().remove(&fingerprint);
        if let Some(link) = link {
            link.stop();
        }
    }
}

/// The wire's name of an error code (`no_such_session`), as the notice
/// carries it: the interface finds the words by it (D91).
pub(crate) fn code_name(error: &molf_proto::CallError) -> String {
    serde_json::to_value(error.code).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn init_logging() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        #[cfg(target_os = "android")]
        {
            use tracing_subscriber::layer::SubscriberExt as _;
            let subscriber = tracing_subscriber::registry().with(tracing_android::layer("molf").expect("logcat"));
            let _ = tracing::subscriber::set_global_default(subscriber);
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::INFO)
                .with_writer(std::io::stderr)
                .try_init();
        }
    });
}
