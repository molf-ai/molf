//! What Kotlin sees of the core (MB1): one `Core`, its hosts and their
//! sessions as records, and two callback interfaces — where the state is
//! kept and who is told when something changed.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use molf_client::Client;
use molf_proto::{AgentState, Call, CallResult, Lifecycle};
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
}

impl Core {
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
