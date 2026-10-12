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
use molf_core::{
    attention::{self, Ask},
    line, lists,
    provider::{Candidate, Capability},
    sessions,
};
use molf_proto::{Call, CallResult, InputEvent, SessionId, SessionInfo, Update};
use molf_tls::{Fingerprint, Identity, PairingLink};

use crate::{
    host::{HostLink, connect_first},
    store::{Storage, Stored, StoredHost},
    types::*,
};

/// A session as the phone names it: its host's fingerprint and the host's
/// id — the key of the phone's order (D210).
pub(crate) type Key = (String, u64);

/// Every host's sessions as one list, and what their agents ask (D249,
/// D259): the core's, as the window holds them too, under one lock. Their
/// effects are carried out after it is let go.
pub(crate) type Lists = lists::Lists<Key>;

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
    /// Something did not happen (D91); the interface finds the words.
    fn notice(&self, host: String, notice: Notice);
    /// An agent waits for an answer or has finished, unseen (MB9): the
    /// interface posts a notification, one per session, replaced.
    fn attention(&self, host: String, session: u64, name: String, state: AgentDot);
    /// The person looked, or the agent moved on: the note is taken back.
    fn attention_gone(&self, host: String, session: u64);
    /// A dictation ended (MB12): `text` recognised, or empty when nothing
    /// was; `delivered` is whether it went into its session — otherwise
    /// the text is the interface's to keep in the clipboard. `notice` is
    /// what to tell the person, one of the `Voice…` ones, or `None` when
    /// there is nothing to.
    fn dictation_done(&self, host: String, session: u64, text: String, delivered: bool, notice: Option<Notice>);
}

pub(crate) struct Inner {
    pub(crate) storage: Arc<dyn Storage>,
    pub(crate) listener: Arc<dyn Listener>,
    pub(crate) device_name: String,
    pub(crate) stored: Mutex<Stored>,
    /// No two of `stored`, `lists` and `links` are ever held together,
    /// nor any of them while waiting for anything or telling the
    /// interface: two hosts' threads tell it at once, and it asks
    /// `hosts()` and `sessions()` back on them. A link's own model lock is
    /// taken under `links`, never the other way. Writing the blob is
    /// waiting too — a Keystore cipher and a file — so it happens after
    /// `stored` is let go (`Inner::write`).
    pub(crate) lists: Mutex<Lists>,
    /// The number of the last state of `stored` turned into bytes, counted
    /// under `stored`.
    made: std::sync::atomic::AtomicU64,
    /// The number of the bytes last handed to `storage`, held while they
    /// are: two writers racing out of `stored` must not let the older
    /// bytes land last.
    written: Mutex<u64>,
    links: Mutex<HashMap<Fingerprint, HostLink>>,
    /// Whether the app is in front: a line is started only then (MB7). One
    /// already running keeps its connection for the grace on its own.
    active: std::sync::atomic::AtomicBool,
    /// The recording under way: its target, and the PCM so far (MB12).
    pub(crate) dictation: Mutex<Option<crate::dictation::Dictation>>,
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
        let mut lists = Lists::default();
        // Nothing is listed yet: restoring the order says nothing to do.
        let _ = lists.apply(lists::Event::Sessions(sessions::Event::Restore(stored.order.clone())));
        Arc::new(Self {
            inner: Arc::new(Inner {
                storage,
                listener,
                device_name,
                stored: Mutex::new(stored),
                lists: Mutex::new(lists),
                made: std::sync::atomic::AtomicU64::new(0),
                written: Mutex::new(0),
                links: Mutex::new(HashMap::new()),
                active: std::sync::atomic::AtomicBool::new(false),
                dictation: Mutex::new(None),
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
        type Live = (Option<String>, ComputerStatus, Candidate<()>);
        let live: HashMap<Fingerprint, Live> = {
            let links = self.inner.links.lock().unwrap();
            links.iter().map(|(fp, link)| (*fp, (link.name(), link.status(), link.candidate(())))).collect()
        };
        // How many sessions each has, and how many agents wait unseen.
        let counts: HashMap<String, (usize, usize)> = {
            let lists = self.inner.lists.lock().unwrap();
            live.keys()
                .map(|fp| {
                    let host = fp.to_string();
                    let all = lists.sessions().of(&host);
                    let waiting = all
                        .iter()
                        .filter(|s| lists.attention().ask(&(host.clone(), s.id.0)) == Some(Ask::Waiting))
                        .count();
                    (fp.to_string(), (all.len(), waiting))
                })
                .collect()
        };
        // A read only: the interface asks this from inside its callbacks,
        // and a write of the blob from here would call it back once more —
        // a callback inside a callback on the core's thread, which the JVM
        // aborts on. The name is remembered where it arrives (`Inner::named`).
        let (stored, voice_host) = {
            let stored = self.inner.stored.lock().unwrap();
            (stored.hosts.clone(), stored.voice_host.clone())
        };
        stored
            .into_iter()
            .map(|host| {
                let link = host.fingerprint().and_then(|fp| live.get(&fp));
                let status = link.map_or(ComputerStatus::NO_LINE, |(_, status, _)| *status);
                let (sessions, waiting) = counts.get(&host.fingerprint).copied().unwrap_or_default();
                // The name a computer gives itself (D218), live or as last
                // remembered.
                let name = link.and_then(|(name, _, _)| name.clone()).unwrap_or(host.name);
                HostInfo {
                    voice: link.is_some_and(|(_, _, c)| c.offers(Capability::Voice)),
                    hears: link.is_some_and(|(_, _, c)| c.serves(Capability::Voice)),
                    voice_host: voice_host.as_deref() == Some(host.fingerprint.as_str()),
                    id: host.fingerprint,
                    name,
                    addrs: host.addrs,
                    status,
                    sessions: sessions as u32,
                    waiting: waiting as u32,
                }
            })
            .collect()
    }

    /// A host's sessions in the person's order (D210): pinned first; a row
    /// pinned elsewhere is at the line (D115, D233).
    pub fn sessions(&self, host: String) -> Vec<SessionRow> {
        let home = self.with_link_value(&host, HostLink::home).flatten();
        let lists = self.inner.lists.lock().unwrap();
        lists
            .sessions()
            .arranged_of(&host)
            .iter()
            .filter_map(|key| lists.sessions().get(key))
            .map(|s| SessionRow::new(s, home.as_deref()))
            .collect()
    }

    /// A pairing link, scanned or pasted (MB4). A known daemon's link only
    /// refreshes its addresses; a new one is paired with the secret and
    /// connected. Blocks for the handshakes: seconds at most.
    pub fn pair(&self, link: String) -> Result<String, CoreError> {
        let link = PairingLink::parse(&link).map_err(|_| CoreError::NotAPairingLink)?;
        let id = link.fingerprint.to_string();
        let addrs: Vec<String> = link.addrs.iter().map(ToString::to_string).collect();
        let known = self.inner.stored.lock().unwrap().hosts.iter().any(|h| h.fingerprint == id);
        // A daemon that no longer lets this phone in (D250) wants the
        // secret again: Pair again is a pairing, not new addresses.
        let not_paired =
            self.with_link_value(&id, HostLink::status).is_some_and(|s| s.reason == ComputerReason::NotPaired);
        if known && !not_paired {
            let write = {
                let mut stored = self.inner.stored.lock().unwrap();
                if let Some(host) = stored.hosts.iter_mut().find(|h| h.fingerprint == id) {
                    host.addrs = addrs;
                    if !link.name.is_empty() {
                        host.name = link.name.clone();
                    }
                }
                self.inner.snapshot(&stored)
            };
            self.inner.write(write);
            // New addresses: the connection starts over with them.
            self.disconnect_host(link.fingerprint);
            self.connect_host(link.fingerprint);
            self.inner.listener.hosts_changed();
            return Ok(id);
        }
        let identity = self.identity();
        let config = molf_tls::client_config(&identity, link.fingerprint).map_err(|error| {
            tracing::warn!("pairing: no TLS configuration: {error}");
            CoreError::Failed
        })?;
        let name = format!("molf-android/{} {}", env!("CARGO_PKG_VERSION"), self.inner.device_name);
        let (framed, hello) = connect_first(&link.addrs, config, &name).map_err(|failure| {
            tracing::info!("pairing: {failure}");
            CoreError::Unreachable
        })?;
        let client = Client::start(framed, hello, Box::new(|_| {})).map_err(|error| {
            tracing::warn!("pairing: the connection did not start: {error}");
            CoreError::Failed
        })?;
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
            other => {
                tracing::warn!(?other, "pairing: an answer that is not one");
                return Err(CoreError::Failed);
            }
        }
        drop(client);
        let fallback = if link.name.is_empty() { id[..8].to_string() } else { link.name.clone() };
        let write = {
            let mut stored = self.inner.stored.lock().unwrap();
            match stored.hosts.iter_mut().find(|h| h.fingerprint == id) {
                Some(host) => {
                    host.addrs = addrs;
                    if !link.name.is_empty() {
                        host.name = link.name.clone();
                    }
                }
                None => stored.hosts.push(StoredHost { fingerprint: id.clone(), name: fallback, addrs }),
            }
            self.inner.snapshot(&stored)
        };
        self.inner.write(write);
        // A line that gave up on the refusal starts over, let in now.
        self.disconnect_host(link.fingerprint);
        self.connect_host(link.fingerprint);
        self.inner.listener.hosts_changed();
        Ok(id)
    }

    /// The host leaves the phone; the daemon keeps the device until it is
    /// revoked there (MB4).
    pub fn forget(&self, host: String) {
        let Some(fingerprint) = Fingerprint::parse(&host) else { return };
        // Out of the store first: a return to the front meanwhile starts a
        // line for every stored host, and would start this one again.
        let write = {
            let mut stored = self.inner.stored.lock().unwrap();
            stored.hosts.retain(|h| h.fingerprint != host);
            // Runs on named it: a choice of a computer the phone no longer
            // has would leave dictation with nobody, everywhere, for good.
            // Back to Automatic.
            if stored.voice_host.as_deref() == Some(host.as_str()) {
                stored.voice_host = None;
            }
            self.inner.snapshot(&stored)
        };
        self.inner.write(write);
        self.disconnect_host(fingerprint);
        let effects = self.inner.lists.lock().unwrap().apply(lists::Event::Dropped(host.clone()));
        // Its notes go with it.
        self.inner.lists_did(effects);
        self.inner.listener.hosts_changed();
    }

    /// What home shows (D149): `wanted` while it stands, else the one
    /// kept, else the first computer; "all" only while there are two or
    /// more. `None` only while nothing is paired. A read only — the
    /// interface asks it from inside its callbacks; it keeps what it shows
    /// with [`set_current`](Self::set_current).
    pub fn current(&self, wanted: Option<Current>) -> Option<Current> {
        let (kept, hosts) = {
            let stored = self.inner.stored.lock().unwrap();
            (stored.current.clone(), stored.hosts.iter().map(|h| h.fingerprint.clone()).collect::<Vec<_>>())
        };
        Current::resolve(wanted, kept, &hosts)
    }

    /// Whether "All computers" can be shown — the rule `current` keeps
    /// it by: two computers or more.
    pub fn all_stands(&self) -> bool {
        let hosts: Vec<String> =
            self.inner.stored.lock().unwrap().hosts.iter().map(|h| h.fingerprint.clone()).collect();
        Current::All.stands(&hosts)
    }

    /// What home shows now, kept for the next launch.
    pub fn set_current(&self, current: Current) {
        let write = {
            let mut stored = self.inner.stored.lock().unwrap();
            if stored.current.as_ref() == Some(&current) {
                return;
            }
            stored.current = Some(current);
            self.inner.snapshot(&stored)
        };
        self.inner.write(write);
    }

    /// Where a new session can open (S5): the paired computers whose line
    /// serves, in the order they were paired.
    pub fn spawn_targets(&self) -> Vec<String> {
        let hosts: Vec<String> =
            self.inner.stored.lock().unwrap().hosts.iter().map(|h| h.fingerprint.clone()).collect();
        self.inner.lists.lock().unwrap().sessions().spawn_targets(hosts)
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

    /// Every line ends and its thread with it, until the next `start`. The
    /// background is not this — its lines keep their connections for the
    /// grace (`background`).
    pub fn stop(&self) {
        self.inner.active.store(false, std::sync::atomic::Ordering::Release);
        let links: Vec<HostLink> = self.inner.links.lock().unwrap().drain().map(|(_, l)| l).collect();
        for link in links {
            link.stop();
        }
        self.inner.listener.hosts_changed();
    }

    /// The app went to the background (MB7, D126): every showing is
    /// detached now, and each line keeps its connection for the grace — a
    /// quick return needs no handshake — then lets it go, before Android
    /// kills the sockets underneath.
    pub fn background(&self) {
        self.inner.active.store(false, std::sync::atomic::Ordering::Release);
        let links = self.inner.links.lock().unwrap();
        for link in links.values() {
            link.tell(line::phone::Event::Backgrounded);
        }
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
                link.tell(line::phone::Event::Foreground);
            }
        }
        // Hosts without a link yet.
        self.start();
    }

    /// The network changed (MB7): every connection is made anew at once
    /// rather than trusted to a socket that may only look open, and a host
    /// out of reach is tried now.
    pub fn network_changed(&self) {
        let links = self.inner.links.lock().unwrap();
        for link in links.values() {
            link.tell(line::phone::Event::NetworkChanged);
        }
    }

    /// The tap on "Can't reach" (D250): the window's Try again — a try now,
    /// and the quick tries again. Pair again is [`pair`](Self::pair).
    pub fn retry_host(&self, host: String) {
        self.with_link(&host, |link| link.tell(line::Event::TryNow { replace: false }.into()));
    }

    // ---------------------------------------------------------------- managing (MB-4)

    /// A new shell in the daemon's home, at this many cells (the phone's
    /// screen). Blocks for the answer; the session's id. A failure is told
    /// as a notice too: the interface has nothing to add to it.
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
        let failed = match answer {
            Some(Some(CallResult::Spawned { session })) => return Ok(session.id.0),
            None => {
                tracing::warn!("spawn: no such computer");
                CoreError::Failed
            }
            Some(None) => CoreError::Unreachable,
            Some(Some(CallResult::Error(error))) => {
                tracing::warn!("spawn refused: {error}");
                CoreError::Failed
            }
            Some(Some(other)) => {
                tracing::warn!(?other, "spawn: an answer that is not one");
                CoreError::Failed
            }
        };
        self.inner.listener.notice(host, Notice::SpawnFailed);
        Err(failed)
    }

    /// A name of the person's; `None` puts the automatic one back (P10).
    pub fn rename(&self, host: String, session: u64, name: Option<String>) {
        self.inner.call(&host, Call::Rename { session: SessionId(session), name }, Notice::RenameRefused);
    }

    /// Into the pinned section or out of it (D115): the row goes to the line
    /// between them — the end of the pinned, the start of the others — in
    /// the phone's order, and its daemon is told the flag. Not while the
    /// host is not connected (D244).
    pub fn set_pinned(&self, host: String, session: u64, pinned: bool) {
        let pin = sessions::Event::Pin((host, session), pinned);
        let effects = self.inner.lists.lock().unwrap().apply(lists::Event::Sessions(pin));
        self.inner.lists_did(effects);
    }

    /// The row dragged to `index` of its host's list — counted once it is
    /// taken out — into the section `pinned` names (S3, D115). The place is
    /// the phone's (D210); a pin is the session's, and its daemon is told.
    /// Across the line only while the host is connected (D244): otherwise
    /// the row goes back to where it was.
    pub fn reorder(&self, host: String, session: u64, index: u32, pinned: bool) {
        let place =
            sessions::Event::Place { key: (host.clone(), session), index: index as usize, pinned, among: Some(host) };
        let effects = self.inner.lists.lock().unwrap().apply(lists::Event::Sessions(place));
        self.inner.lists_did(effects);
    }

    /// What Stop does to this session (S2): ask first when an agent ends
    /// with it, else end it. `None` when it is gone. A question: nothing
    /// is sent.
    pub fn stop_of(&self, host: String, session: u64) -> Option<Stop> {
        self.inner.lists.lock().unwrap().sessions().stop(&(host, session)).map(Stop::from)
    }

    /// Ends this incarnation of the session (DM10) — the one `stop_of`
    /// named: a shell that replaced it meanwhile lives on.
    pub fn stop_session(&self, host: String, session: u64, incarnation: u32) {
        self.with_link(&host, |link| {
            link.send(Call::Kill { session: SessionId(session), incarnation, if_idle: false })
        });
    }

    /// The person looked at this session (P36): told once until its daemon
    /// answers.
    pub fn mark_seen(&self, host: String, session: u64) {
        let looked = attention::Event::Looked((host, session));
        let effects = self.inner.lists.lock().unwrap().apply(lists::Event::Attention(looked));
        self.inner.lists_did(effects);
    }
}

impl Core {
    /// Runs `f` on the host's link under `links`: `f` does not wait.
    pub(crate) fn with_link_value<T>(&self, host: &str, f: impl FnOnce(&HostLink) -> T) -> Option<T> {
        let fingerprint = Fingerprint::parse(host)?;
        let links = self.inner.links.lock().unwrap();
        links.get(&fingerprint).map(f)
    }

    pub(crate) fn with_link(&self, host: &str, f: impl FnOnce(&HostLink)) {
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        let links = self.inner.links.lock().unwrap();
        if let Some(link) = links.get(&fingerprint) {
            f(link);
        }
    }

    /// Something to tell the person (D91).
    pub(crate) fn notify(&self, host: String, notice: Notice) {
        self.inner.listener.notice(host, notice);
    }

    /// What the person typed or pasted: it goes to the pty and ends a
    /// selection, as on the desk (T5).
    pub(crate) fn input(&self, host: &str, session: u64, event: InputEvent) {
        let incarnation = self.incarnation(host, session);
        self.with_link(host, |link| {
            link.select(SessionId(session), |showing| showing.selection = None);
            link.input(SessionId(session), incarnation, event);
        });
    }

    /// The incarnation input to this session is stamped with (PR12).
    pub(crate) fn incarnation(&self, host: &str, session: u64) -> Option<u32> {
        self.inner.lists.lock().unwrap().sessions().incarnation(&(host.to_string(), session))
    }

    /// The phone's identity, made at the first pairing (D126).
    fn identity(&self) -> Identity {
        // Made under the lock: two callers at once must not each make one.
        let (identity, write) = {
            let mut stored = self.inner.stored.lock().unwrap();
            if let Some(identity) = stored.identity() {
                return identity;
            }
            let identity = Identity::generate(&self.inner.device_name);
            stored.identity = Some((identity.key_pem().to_string(), identity.certificate_pem().to_string()));
            (identity, self.inner.snapshot(&stored))
        };
        self.inner.write(write);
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
        links.insert(fingerprint, HostLink::start(fingerprint, addrs, identity, self.inner.clone()));
    }

    fn disconnect_host(&self, fingerprint: Fingerprint) {
        let link = self.inner.links.lock().unwrap().remove(&fingerprint);
        if let Some(link) = link {
            link.stop();
        }
    }
}

/// The blob of one state of `stored`, numbered in the order the states
/// were made.
pub(crate) struct Snapshot {
    number: u64,
    bytes: Vec<u8>,
}

impl Inner {
    /// The state as it stands, to be written once `stored` is let go. The
    /// guard is asked for so the number is taken under the lock: numbers
    /// then follow the order of the changes.
    pub(crate) fn snapshot(&self, stored: &std::sync::MutexGuard<'_, Stored>) -> Option<Snapshot> {
        let bytes = stored.bytes()?;
        let number = self.made.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        Some(Snapshot { number, bytes })
    }

    /// Hands the bytes to the interface's storage with `stored` let go:
    /// a reader of the state — `dictation_host` on the main thread — does
    /// not wait for a Keystore cipher. Bytes older than ones already
    /// written are dropped: the newer state has landed, and a late writer
    /// would put the older one back.
    pub(crate) fn write(&self, snapshot: Option<Snapshot>) {
        let Some(Snapshot { number, bytes }) = snapshot else { return };
        let mut written = self.written.lock().unwrap();
        if number < *written {
            return;
        }
        self.storage.save(bytes);
        *written = number;
    }

    /// The name a computer gives itself replaces the one it was paired
    /// under, and is remembered for when it is away (D218). Told by the
    /// host's thread, never from inside a callback of the interface.
    pub(crate) fn named(&self, host: &str, name: &str) {
        let write = {
            let mut stored = self.stored.lock().unwrap();
            let Some(kept) = stored.hosts.iter_mut().find(|h| h.fingerprint == host) else { return };
            if kept.name == name {
                return;
            }
            kept.name = name.to_string();
            self.snapshot(&stored)
        };
        self.write(write);
    }

    /// The line to `host` serves, or no longer does: pins and "seen" wait
    /// for it (D244).
    pub(crate) fn online(&self, host: &str, online: bool) {
        self.lists_take(lists::Event::Online(host.to_string(), online));
    }

    /// `host`'s whole list.
    pub(crate) fn listed(&self, host: &str, list: Vec<SessionInfo>) {
        self.lists_take(lists::Event::Listed(host.to_string(), list));
    }

    /// An update of `host`'s list.
    pub(crate) fn updated(&self, host: &str, update: Update) {
        self.lists_take(lists::Event::Update(host.to_string(), update));
    }

    /// One event of the lists, under their lock; its effects after it.
    fn lists_take(&self, event: lists::Event<Key>) {
        let effects = self.lists.lock().unwrap().apply(event);
        self.lists_did(effects);
    }

    /// What the list and the attention said, carried out with no lock of
    /// the core held: the list's first, then the attention's.
    pub(crate) fn lists_did(&self, effects: Vec<lists::Effect<Key>>) {
        let mut changed: Vec<String> = Vec::new();
        let mut order = false;
        let mut notes = Vec::new();
        for effect in effects {
            let effect = match effect {
                lists::Effect::Sessions(effect) => effect,
                lists::Effect::Attention(effect) => {
                    notes.push(effect);
                    continue;
                }
            };
            match effect {
                sessions::Effect::SetPinned { key: (host, session), pinned } => {
                    self.call(&host, Call::SetPinned { session: SessionId(session), pinned }, Notice::PinRefused)
                }
                sessions::Effect::Rows(host) | sessions::Effect::Refused(host) => {
                    if !changed.contains(&host) {
                        changed.push(host);
                    }
                }
                sessions::Effect::OrderChanged => order = true,
                sessions::Effect::Arranged => {}
            }
        }
        if order {
            let order = self.lists.lock().unwrap().sessions().order().clone();
            let write = {
                let mut stored = self.stored.lock().unwrap();
                stored.order = order;
                self.snapshot(&stored)
            };
            self.write(write);
        }
        for host in changed {
            self.listener.sessions_changed(host);
        }
        for effect in notes {
            match effect {
                attention::Effect::Note((host, session), ask) => {
                    let name =
                        self.lists.lock().unwrap().sessions().get(&(host.clone(), session)).map(|s| s.name.clone());
                    let dot = match ask {
                        Ask::Waiting => AgentDot::Waiting,
                        Ask::Done => AgentDot::Done,
                    };
                    self.listener.attention(host, session, name.unwrap_or_default(), dot);
                }
                attention::Effect::Retract((host, session)) => self.listener.attention_gone(host, session),
                attention::Effect::MarkSeen((host, session)) => {
                    self.send(&host, Call::MarkSeen { session: SessionId(session) })
                }
            }
        }
    }

    fn send(&self, host: &str, call: Call) {
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        let client = self.links.lock().unwrap().get(&fingerprint).and_then(HostLink::client);
        if let Some(client) = client {
            client.send(call);
        }
    }

    /// A call whose refusal is `refused`, told; its success needs no
    /// answer.
    fn call(&self, host: &str, call: Call, refused: Notice) {
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        let client = self.links.lock().unwrap().get(&fingerprint).and_then(HostLink::client);
        let (listener, host) = (self.listener.clone(), host.to_string());
        if let Some(client) = client {
            client.request_with(call, move |result| {
                if let CallResult::Error(error) = result {
                    tracing::warn!("refused: {error}");
                    listener.notice(host, Notice::refused(&error, refused));
                }
            });
        }
    }
}

/// Where a row carried across the list stands while it is carried (S3):
/// `molf_core`'s rule over the rows as shown, asked when what the row is
/// over changes — not on every frame of the gesture. `None`: it stays.
#[uniffi::export]
pub fn carry(rows: Vec<ShownRow>, moving: u64, over: Over) -> Option<Slot> {
    let rows: Vec<(u64, bool)> = rows.iter().map(|r| (r.id, r.pinned)).collect();
    let over = match over {
        Over::Row { id, after } => sessions::Over::Row { key: id, after },
        Over::Top => sessions::Over::Top,
        Over::Line { below } => sessions::Over::Line { below },
    };
    sessions::carry(&rows, &moving, over).map(|(index, pinned)| Slot { index: index as u32, pinned })
}

/// The extra key rows of daemon.jsonc's defaults (MB6): what a computer
/// that has not sent its own shows.
#[uniffi::export]
pub fn default_extra_keys() -> Vec<ExtraKeyRow> {
    ExtraKeyRow::defaults()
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
