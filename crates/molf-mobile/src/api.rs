//! What Kotlin sees of the core (MB1): one `Core`, and two callback
//! interfaces — where the state is kept and who is told when something
//! changed. Here: the hosts, their lifetime with the app's, and managing
//! sessions. A showing's screen and keys are `terminal.rs`, dictation is
//! `dictation.rs`, the records they hand out `types.rs`.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use molf_client::Client;
use molf_proto::{Call, CallResult, InputEvent, SessionId};
use molf_tls::{Fingerprint, Identity, PairingLink};

use crate::{
    host::{HostLink, Msg, connect_first},
    store::{Storage, Stored, StoredHost},
    types::*,
};

/// How long connections outlive the app's trip to the background (D126).
pub const BACKGROUND_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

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
    /// An agent waits for an answer or has finished, unseen (MB9): the
    /// interface posts a notification, one per session, replaced.
    fn attention(&self, host: String, session: u64, name: String, state: AgentDot);
    /// The person looked, or the agent moved on: the note is taken back.
    fn attention_gone(&self, host: String, session: u64);
    /// A dictation ended (MB12): `text` recognised, or empty when nothing
    /// was; `delivered` is whether it went into its session — otherwise
    /// the text is the interface's to keep in the clipboard. `notice` is
    /// what to tell the person, as a code (`voice_nothing_heard`,
    /// `voice_terminal_gone`, `voice_no_api_key`, `voice_too_long`,
    /// `voice_refused`, `voice_failed`), or empty when there is nothing to.
    fn dictation_done(&self, host: String, session: u64, text: String, delivered: bool, notice: String);
}

pub(crate) struct Inner {
    pub(crate) storage: Arc<dyn Storage>,
    pub(crate) listener: Arc<dyn Listener>,
    device_name: String,
    pub(crate) stored: Mutex<Stored>,
    /// Never held together with `stored`, whichever is taken first, nor
    /// while waiting for anything: two hosts' threads tell the interface at
    /// once, and the interface asks `hosts()` and `sessions()` back on them.
    /// A link's own model lock is taken under it, never the other way.
    links: Mutex<HashMap<Fingerprint, HostLink>>,
    /// Whether the app is in front: hosts are connected only then (MB7).
    active: Arc<std::sync::atomic::AtomicBool>,
    /// The recording under way: its target, and the PCM so far (MB12).
    pub(crate) dictation: Mutex<Option<crate::dictation::Dictation>>,
    /// Counts the trips to the background, so a return cancels the
    /// closing that the last trip scheduled.
    background_trips: Mutex<u64>,
}

/// The core. One per process, made by the interface with its storage and
/// its listener.
#[derive(uniffi::Object)]
pub struct Core {
    pub(crate) inner: Arc<Inner>,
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
                active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                dictation: Mutex::new(None),
                background_trips: Mutex::new(0),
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
        // What the links know is read first and `links` let go before
        // `stored` is taken: the two are never held together (see `Inner`).
        type Live = (Option<String>, (HostState, usize, usize), bool);
        let live: HashMap<Fingerprint, Live> = {
            let links = self.inner.links.lock().unwrap();
            links.iter().map(|(fp, link)| (*fp, (link.name(), link.summary(), link.voice()))).collect()
        };
        let (stored, voice_host) = {
            let mut stored = self.inner.stored.lock().unwrap();
            // The name a computer gives itself replaces the one it was
            // paired under, and is remembered for when it is away (D218).
            let mut renamed = false;
            for host in &mut stored.hosts {
                let named = host.fingerprint().and_then(|fp| live.get(&fp)).and_then(|(name, _, _)| name.clone());
                if let Some(name) = named.filter(|name| *name != host.name) {
                    host.name = name;
                    renamed = true;
                }
            }
            if renamed {
                stored.save(self.inner.storage.as_ref());
            }
            (stored.hosts.clone(), stored.voice_host.clone())
        };
        stored
            .into_iter()
            .map(|host| {
                let link = host.fingerprint().and_then(|fp| live.get(&fp));
                let (state, sessions, waiting) = link.map_or((HostState::Offline, 0, 0), |(_, summary, _)| *summary);
                HostInfo {
                    voice: link.is_some_and(|(_, _, voice)| *voice),
                    voice_host: voice_host.as_deref() == Some(host.fingerprint.as_str()),
                    id: host.fingerprint,
                    name: host.name,
                    addrs: host.addrs,
                    state,
                    sessions: sessions as u32,
                    waiting: waiting as u32,
                }
            })
            .collect()
    }

    /// A host's sessions in the person's order (D210): pinned first. A row
    /// whose side the daemon changed since the last look goes to the line
    /// first (D115, D233).
    pub fn sessions(&self, host: String) -> Vec<SessionRow> {
        // The flips and sides are read under `links`, which is let go
        // before `stored` is taken: the two are never held together.
        let news = self.with_link_value(&host, |link| {
            let flipped = link.take_flipped();
            let sides = link.sessions(|all, _| all.iter().map(|s| (s.id.0, s.pinned)).collect::<Vec<_>>());
            (flipped, sides)
        });
        let order = {
            let mut stored = self.inner.stored.lock().unwrap();
            if let Some((flipped, sides)) = news.filter(|(flipped, _)| !flipped.is_empty()) {
                for session in flipped {
                    let rows = sides.iter().map(|(id, pinned)| ((host.clone(), *id), *pinned));
                    stored.order.pin(rows, (host.clone(), session.0));
                }
                stored.save(self.inner.storage.as_ref());
            }
            stored.order.clone()
        };
        self.with_link_value(&host, |link| {
            link.sessions(|all, home| {
                let arranged = order.arrange(all.iter().map(|s| ((host.clone(), s.id.0), s.pinned)));
                arranged
                    .iter()
                    .filter_map(|(_, id)| all.iter().find(|s| s.id.0 == *id))
                    .map(|s| SessionRow::new(s, home))
                    .collect()
            })
        })
        .unwrap_or_default()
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
            // Runs on named it: a choice of a computer the phone no longer
            // has would leave dictation with nobody, everywhere, for good.
            // Back to Automatic.
            if stored.voice_host.as_deref() == Some(host.as_str()) {
                stored.voice_host = None;
            }
            stored.save(self.inner.storage.as_ref());
        }
        self.inner.listener.hosts_changed();
    }

    /// The computer home shows, as the interface last said (D149): kept
    /// with the hosts, and opaque here — the interface checks it is still
    /// one of them.
    pub fn current_host(&self) -> Option<String> {
        self.inner.stored.lock().unwrap().current.clone()
    }

    pub fn set_current_host(&self, host: String) {
        let mut stored = self.inner.stored.lock().unwrap();
        if stored.current.as_deref() != Some(host.as_str()) {
            stored.current = Some(host);
            stored.save(self.inner.storage.as_ref());
        }
    }

    /// The app is in front: every host is connected and kept so.
    pub fn start(&self) {
        self.inner.active.store(true, std::sync::atomic::Ordering::Release);
        let hosts: Vec<Fingerprint> =
            self.inner.stored.lock().unwrap().hosts.iter().filter_map(StoredHost::fingerprint).collect();
        for host in hosts {
            self.connect_host(host);
        }
        self.inner.listener.hosts_changed();
    }

    /// The app went to the background: every connection is closed.
    pub fn stop(&self) {
        self.inner.active.store(false, std::sync::atomic::Ordering::Release);
        let links: Vec<HostLink> = self.inner.links.lock().unwrap().drain().map(|(_, l)| l).collect();
        for link in links {
            link.stop();
        }
        self.inner.listener.hosts_changed();
    }

    /// The app went to the background (MB7, D126): every showing is
    /// detached now, and the connections are kept for `BACKGROUND_GRACE`
    /// — a quick return needs no handshake — then closed, before Android
    /// kills the sockets underneath.
    pub fn background(&self) {
        self.inner.active.store(false, std::sync::atomic::Ordering::Release);
        let trip = {
            let mut trips = self.inner.background_trips.lock().unwrap();
            *trips += 1;
            *trips
        };
        {
            let links = self.inner.links.lock().unwrap();
            for link in links.values() {
                link.detach_all();
            }
        }
        let inner = self.inner.clone();
        std::thread::Builder::new()
            .name("background grace".into())
            .spawn(move || {
                std::thread::sleep(BACKGROUND_GRACE);
                // Back meanwhile: this trip is over and nothing is closed.
                if *inner.background_trips.lock().unwrap() != trip
                    || inner.active.load(std::sync::atomic::Ordering::Acquire)
                {
                    return;
                }
                // The connections go; the links and their showings stay
                // for the return, which attaches every screen again.
                let links = inner.links.lock().unwrap();
                for link in links.values() {
                    if link.connected() {
                        link.order(Msg::Reconnect);
                    }
                }
            })
            .expect("grace thread");
    }

    /// The app is in front again: connections still held are proved alive
    /// by a ping and their showings attached again with a full screen;
    /// closed ones are made anew (MB7). Returns at once — the pings are
    /// each host's thread's to wait for, and the app calls this from its
    /// main thread.
    pub fn foreground(&self) {
        self.inner.active.store(true, std::sync::atomic::Ordering::Release);
        {
            let links = self.inner.links.lock().unwrap();
            for link in links.values() {
                link.order(Msg::Return);
            }
        }
        // Hosts without a link yet.
        self.start();
    }

    /// The network changed (MB7): every connection is made anew at once
    /// rather than trusted to a socket that may only look open.
    pub fn network_changed(&self) {
        let links = self.inner.links.lock().unwrap();
        for link in links.values() {
            link.order(Msg::Reconnect);
        }
    }

    // ---------------------------------------------------------------- managing (MB-4)

    /// A new shell in the daemon's home, at this many cells (the phone's
    /// screen). Blocks for the answer; the session's id.
    pub fn spawn(&self, host: String, cols: u16, rows: u16) -> Result<u64, CoreError> {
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
        // The connection is taken out first: the answer is waited for with
        // no lock of the core held.
        let answer = self
            .with_link_value(&host, HostLink::client)
            .map(|client| client.map(|client| client.call_blocking(Call::Spawn(spawn), crate::host::CONNECT_TIMEOUT)));
        match answer {
            None => Err(CoreError::Failed),
            Some(None) => Err(CoreError::Unreachable),
            Some(Some(CallResult::Spawned { session })) => Ok(session.id.0),
            Some(Some(CallResult::Error(error))) => {
                tracing::warn!("spawn refused: {error}");
                self.inner.listener.notice(host, code_name(&error));
                Err(CoreError::Failed)
            }
            Some(Some(_)) => Err(CoreError::Failed),
        }
    }

    /// A name of the person's; `None` puts the automatic one back (P10).
    pub fn rename(&self, host: String, session: u64, name: Option<String>) {
        self.call(&host, Call::Rename { session: SessionId(session), name });
    }

    /// Into the pinned section or out of it (D115): the row goes to the line
    /// between them — the end of the pinned, the start of the others — in
    /// the phone's order (`Order::pin`, D233), and its daemon is told the
    /// flag.
    /// Not while the host is not connected (D244): the daemon could not be
    /// told, and its next list would put the flag back with the row moved.
    pub fn set_pinned(&self, host: String, session: u64, pinned: bool) {
        let Some(rows) = self
            .with_link_value(&host, |link| {
                link.client()
                    .is_some()
                    .then(|| link.sessions(|all, _| all.iter().map(|s| (s.id.0, s.pinned)).collect::<Vec<_>>()))
            })
            .flatten()
        else {
            return;
        };
        if rows.iter().any(|(id, was)| *id == session && *was != pinned) {
            self.with_link(&host, |link| link.set_pinned(SessionId(session), pinned));
            let mut stored = self.inner.stored.lock().unwrap();
            stored.order.retain(|(h, id)| *h != host || rows.iter().any(|(r, _)| r == id));
            let sides = rows.iter().map(|(id, was)| ((host.clone(), *id), if *id == session { pinned } else { *was }));
            stored.order.pin(sides, (host.clone(), session));
            stored.save(self.inner.storage.as_ref());
        }
        self.call(&host, Call::SetPinned { session: SessionId(session), pinned });
        self.inner.listener.sessions_changed(host);
    }

    /// The row dragged to `index` of its host's list — counted once it is
    /// taken out — into the section `pinned` names (S3, D115). The place is
    /// the phone's (D210), kept with the hosts; a pin is the session's, and
    /// its daemon is told. Across the line only while the host is
    /// connected (D244), as `set_pinned`.
    pub fn reorder(&self, host: String, session: u64, index: u32, pinned: bool) {
        let Some((rows, connected)) = self.with_link_value(&host, |link| {
            (
                link.sessions(|all, _| all.iter().map(|s| (s.id.0, s.pinned)).collect::<Vec<_>>()),
                link.client().is_some(),
            )
        }) else {
            return;
        };
        let was = rows.iter().find(|(id, _)| *id == session).map(|(_, pinned)| *pinned);
        if was.is_none() {
            return;
        }
        if was != Some(pinned) && !connected {
            // The row was dropped across the line on the screen: it goes
            // back to where the core has it.
            self.inner.listener.sessions_changed(host);
            return;
        }
        {
            let mut stored = self.inner.stored.lock().unwrap();
            // Forgotten here: what this host no longer has.
            stored.order.retain(|(h, id)| *h != host || rows.iter().any(|(r, _)| r == id));
            let shown = stored.order.arrange(rows.iter().map(|(id, pinned)| ((host.clone(), *id), *pinned)));
            stored.order.place(&shown, (host.clone(), session), index as usize);
            stored.save(self.inner.storage.as_ref());
        }
        // The flag alone: the place is the one dragged to, not the line
        // `set_pinned` would put it at; on the list at once, so that the
        // daemon's echo is no change of side.
        if was != Some(pinned) {
            self.with_link(&host, |link| link.set_pinned(SessionId(session), pinned));
            self.call(&host, Call::SetPinned { session: SessionId(session), pinned });
        }
        self.inner.listener.sessions_changed(host);
    }

    /// Ends the process and the session (DM10). The question about a
    /// living agent is the interface's to ask first.
    pub fn stop_session(&self, host: String, session: u64) {
        self.with_link(&host, |link| {
            if let Some(incarnation) = link.incarnation(SessionId(session)) {
                link.send(Call::Kill { session: SessionId(session), incarnation, if_idle: false });
            }
        });
    }

    /// The person looked at this session (P36).
    pub fn mark_seen(&self, host: String, session: u64) {
        self.with_link(&host, |link| link.send(Call::MarkSeen { session: SessionId(session) }));
    }
}

impl Core {
    /// Runs `f` on the host's link under `links`: `f` does not wait.
    pub(crate) fn with_link_value<T>(&self, host: &str, f: impl FnOnce(&HostLink) -> T) -> Option<T> {
        let fingerprint = Fingerprint::parse(host)?;
        let links = self.inner.links.lock().unwrap();
        links.get(&fingerprint).map(f)
    }

    /// A call whose refusal is a notice; its success needs no answer.
    fn call(&self, host: &str, call: Call) {
        let listener = self.inner.listener.clone();
        let host_id = host.to_string();
        self.with_link(host, |link| {
            link.request(call, move |result| {
                if let CallResult::Error(error) = result {
                    tracing::warn!("refused: {error}");
                    listener.notice(host_id, code_name(&error));
                }
            });
        });
    }

    pub(crate) fn with_link(&self, host: &str, f: impl FnOnce(&HostLink)) {
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        let links = self.inner.links.lock().unwrap();
        if let Some(link) = links.get(&fingerprint) {
            f(link);
        }
    }

    /// Something to tell the person, by its code (D91).
    pub(crate) fn notify(&self, host: String, code: String) {
        self.inner.listener.notice(host, code);
    }

    /// What the person typed or pasted: it goes to the pty and ends a
    /// selection, as on the desk (T5).
    pub(crate) fn input(&self, host: &str, session: u64, event: InputEvent) {
        self.with_link(host, |link| {
            link.select(SessionId(session), |showing| showing.selection = None);
            link.input(SessionId(session), event);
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

    /// `stored` and `links` are taken one after the other, never one under
    /// the other (see `Inner::links`); a link made meanwhile by another
    /// caller is checked for again under `links`.
    fn connect_host(&self, fingerprint: Fingerprint) {
        if !self.inner.active.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        if self.inner.links.lock().unwrap().contains_key(&fingerprint) {
            return;
        }
        let addrs: Vec<SocketAddr> = {
            let stored = self.inner.stored.lock().unwrap();
            let Some(host) = stored.hosts.iter().find(|h| h.fingerprint() == Some(fingerprint)) else { return };
            host.addrs.iter().filter_map(|a| a.parse().ok()).collect()
        };
        let identity = self.identity();
        let mut links = self.inner.links.lock().unwrap();
        // Made meanwhile by another caller: that one stands.
        if links.contains_key(&fingerprint) {
            return;
        }
        links.insert(
            fingerprint,
            HostLink::start(
                fingerprint,
                addrs,
                identity,
                self.inner.listener.clone(),
                self.inner.device_name.clone(),
                self.inner.active.clone(),
            ),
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
            let _ =
                tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_writer(std::io::stderr).try_init();
        }
    });
}
