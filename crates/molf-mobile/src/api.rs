//! What Kotlin sees of the core (MB1): one `Core`, and two callback
//! interfaces — where the state is kept and who is told when something
//! changed. Here: the computers, their lifetime with the app's, and managing
//! sessions. A showing's screen and keys are `terminal.rs`, dictation is
//! `dictation.rs`, the records they hand out `types.rs`.

use std::{collections::HashMap, net::SocketAddr, sync::Arc};

use molf_client::Client;
use molf_core::{
    attention::{self, Ask},
    line, lists,
    order::Order,
    provider::{Candidate, Capability},
    sessions,
};
use molf_proto::{Call, CallResult, DaemonState, InputEvent, SessionId, Update};
use molf_tls::{Fingerprint, Identity, PairingLink};
use parking_lot::Mutex;

use crate::{
    computer::{ComputerLink, connect_first},
    store::{Storage, Stored, StoredComputer},
    types::*,
};

/// Every computer's sessions as one list, and what their agents ask (D249,
/// D259): the core's, as the window holds them too, under one lock. Their
/// effects are carried out after it is let go.
pub(crate) type Lists = lists::Lists<Key>;

/// The phone's name of a session, by which the lists know it.
pub(crate) type Key = crate::types::SessionId;

/// Told on the core's threads; the interface hops to its own.
#[uniffi::export(with_foreign)]
pub trait Listener: Send + Sync {
    /// A computer appeared, went, or changed state or counts.
    fn computers_changed(&self);
    /// The list of this computer's sessions changed.
    fn sessions_changed(&self, computer: String);
    /// The screen of a showing changed: `screen()` has a new picture.
    fn screen_changed(&self, computer: String, session: u64);
    /// The computer's extra key rows arrived or changed (MB6).
    fn settings_changed(&self, computer: String);
    /// Something did not happen (D91); the interface finds the words.
    fn notice(&self, computer: String, notice: Notice);
    /// An agent waits for an answer or has finished, unseen (MB9): the
    /// interface posts a notification, one per session, replaced.
    fn attention(&self, computer: String, session: u64, name: String, state: AgentDot);
    /// The person looked, or the agent moved on: the note is taken back.
    fn attention_gone(&self, computer: String, session: u64);
    /// A dictation ended (MB12): `text` recognised, or empty when nothing
    /// was; `delivered` is whether it went into its session — otherwise
    /// the text is the interface's to keep in the clipboard. `notice` is
    /// what to tell the person, one of the `Voice…` ones, or `None` when
    /// there is nothing to. `daemon_on` names the computer whose daemon the
    /// notice is about, by its name, only while there are several (D258):
    /// with one, "the daemon" says it all.
    fn dictation_done(
        &self,
        computer: String,
        session: u64,
        text: String,
        delivered: bool,
        notice: Option<Notice>,
        daemon_on: Option<String>,
    );
}

pub(crate) struct Inner {
    pub(crate) storage: Arc<dyn Storage>,
    pub(crate) listener: Arc<dyn Listener>,
    pub(crate) device_name: String,
    pub(crate) stored: Mutex<Stored>,
    /// No two of `stored`, `lists` and `links` are ever held together,
    /// nor any of them while waiting for anything or telling the
    /// interface: two computers' threads tell it at once, and it asks
    /// `computers()` and `sessions()` back on them. A link's own model lock is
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
    /// The number of the last copy of the order taken out of `lists`,
    /// counted under `lists`; and of the one last put into `stored`,
    /// changed under `stored`. The two locks are never held together, so
    /// two threads that both saw the order change may reach `stored` in
    /// either order: the copy taken later wins, the earlier one is dropped.
    order_taken: std::sync::atomic::AtomicU64,
    order_kept: std::sync::atomic::AtomicU64,
    links: Mutex<HashMap<Fingerprint, ComputerLink>>,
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
                order_taken: std::sync::atomic::AtomicU64::new(0),
                order_kept: std::sync::atomic::AtomicU64::new(0),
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
        self.inner.stored.lock().identity().map(|i| i.fingerprint.to_string())
    }

    pub fn computers(&self) -> Vec<ComputerInfo> {
        // What the links know is read first and `links` let go before
        // `stored` is taken: the two are never held together (see `Inner`).
        type Live = (Option<String>, ComputerStatus, Candidate<()>);
        let live: HashMap<Fingerprint, Live> = {
            let links = self.inner.links.lock();
            links.iter().map(|(fp, link)| (*fp, (link.name(), link.status(), link.candidate(())))).collect()
        };
        // How many sessions each has, and how many agents wait unseen.
        let counts: HashMap<String, (usize, usize)> = {
            let lists = self.inner.lists.lock();
            live.keys()
                .map(|fp| {
                    let computer = fp.to_string();
                    let all = lists.sessions().of(&computer);
                    let waiting = all
                        .iter()
                        .filter(|s| lists.attention().ask(&Key::new(computer.clone(), s.id.0)) == Some(Ask::Waiting))
                        .count();
                    (fp.to_string(), (all.len(), waiting))
                })
                .collect()
        };
        // A read only: the interface asks this from inside its callbacks,
        // and a write of the blob from here would call it back once more —
        // a callback inside a callback on the core's thread, which the JVM
        // aborts on. The name is remembered where it arrives (`Inner::named`).
        let (stored, voice_computer) = {
            let stored = self.inner.stored.lock();
            (stored.computers.clone(), stored.voice_computer.clone())
        };
        stored
            .into_iter()
            .map(|computer| {
                let link = computer.fingerprint().and_then(|fp| live.get(&fp));
                let status = link.map_or(ComputerStatus::NO_LINE, |(_, status, _)| *status);
                let (sessions, waiting) = counts.get(&computer.fingerprint).copied().unwrap_or_default();
                // The name a computer gives itself (D218), live or as last
                // remembered.
                let name = link.and_then(|(name, _, _)| name.clone()).unwrap_or(computer.name);
                ComputerInfo {
                    voice: link.is_some_and(|(_, _, c)| c.offers(Capability::Voice)),
                    hears: link.is_some_and(|(_, _, c)| c.serves(Capability::Voice)),
                    voice_computer: voice_computer.as_deref() == Some(computer.fingerprint.as_str()),
                    id: computer.fingerprint,
                    name,
                    addrs: computer.addrs,
                    status,
                    sessions: sessions as u32,
                    waiting: waiting as u32,
                }
            })
            .collect()
    }

    /// A computer's sessions in the person's order (D210): pinned first; a row
    /// pinned elsewhere is at the line (D115, D233).
    pub fn sessions(&self, computer: String) -> Vec<SessionRow> {
        let home = self.with_link_value(&computer, ComputerLink::home).flatten();
        let lists = self.inner.lists.lock();
        lists
            .sessions()
            .arranged_of(&computer)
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
        let known = self.inner.stored.lock().computers.iter().any(|h| h.fingerprint == id);
        // A daemon that no longer lets this phone in (D250) wants the
        // secret again: Pair again is a pairing, not new addresses.
        let not_paired =
            self.with_link_value(&id, ComputerLink::status).is_some_and(|s| s.reason == ComputerReason::NotPaired);
        if known && !not_paired {
            let write = {
                let mut stored = self.inner.stored.lock();
                if let Some(computer) = stored.computers.iter_mut().find(|h| h.fingerprint == id) {
                    computer.addrs = addrs;
                    if !link.name.is_empty() {
                        computer.name = link.name.clone();
                    }
                }
                self.inner.snapshot(&stored)
            };
            self.inner.write(write);
            // New addresses: the connection starts over with them.
            self.disconnect_computer(link.fingerprint);
            self.connect_computer(link.fingerprint);
            self.inner.listener.computers_changed();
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
            crate::computer::CONNECT_TIMEOUT,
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
            let mut stored = self.inner.stored.lock();
            match stored.computers.iter_mut().find(|h| h.fingerprint == id) {
                Some(computer) => {
                    computer.addrs = addrs;
                    if !link.name.is_empty() {
                        computer.name = link.name.clone();
                    }
                }
                None => stored.computers.push(StoredComputer { fingerprint: id.clone(), name: fallback, addrs }),
            }
            self.inner.snapshot(&stored)
        };
        self.inner.write(write);
        // A line that gave up on the refusal starts over, let in now.
        self.disconnect_computer(link.fingerprint);
        self.connect_computer(link.fingerprint);
        self.inner.listener.computers_changed();
        Ok(id)
    }

    /// The computer leaves the phone; the daemon keeps the device until it is
    /// revoked there (MB4).
    pub fn forget(&self, computer: String) {
        let Some(fingerprint) = Fingerprint::parse(&computer) else { return };
        // Out of the store first: a return to the front meanwhile starts a
        // line for every stored computer, and would start this one again.
        let write = {
            let mut stored = self.inner.stored.lock();
            stored.computers.retain(|h| h.fingerprint != computer);
            // Runs on named it: a choice of a computer the phone no longer
            // has would leave dictation with nobody, everywhere, for good.
            // Back to Automatic.
            if stored.voice_computer.as_deref() == Some(computer.as_str()) {
                stored.voice_computer = None;
            }
            self.inner.snapshot(&stored)
        };
        self.inner.write(write);
        self.disconnect_computer(fingerprint);
        let effects = self.inner.lists.lock().apply(lists::Event::Dropped(computer.clone()));
        // Its notes go with it.
        self.inner.lists_did(effects);
        self.inner.listener.computers_changed();
    }

    /// What home shows (D149): `wanted` while it stands, else the one
    /// kept, else the first computer; "all" only while there are two or
    /// more. `None` only while nothing is paired. A read only — the
    /// interface asks it from inside its callbacks; it keeps what it shows
    /// with [`set_current`](Self::set_current).
    pub fn current(&self, wanted: Option<Current>) -> Option<Current> {
        let (kept, computers) = {
            let stored = self.inner.stored.lock();
            (stored.current.clone(), stored.computers.iter().map(|h| h.fingerprint.clone()).collect::<Vec<_>>())
        };
        Current::resolve(wanted, kept, &computers)
    }

    /// Whether "All computers" can be shown — the rule `current` keeps
    /// it by: two computers or more.
    pub fn all_stands(&self) -> bool {
        let computers: Vec<String> = self.inner.stored.lock().computers.iter().map(|h| h.fingerprint.clone()).collect();
        Current::All.stands(&computers)
    }

    /// What home shows now, kept for the next launch.
    pub fn set_current(&self, current: Current) {
        let write = {
            let mut stored = self.inner.stored.lock();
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
        let computers: Vec<String> = self.inner.stored.lock().computers.iter().map(|h| h.fingerprint.clone()).collect();
        self.inner.lists.lock().sessions().spawn_targets(computers)
    }

    /// The app went to the background (MB7, D126): every showing is
    /// detached now, and each line keeps its connection for the grace — a
    /// quick return needs no handshake — then lets it go, before Android
    /// kills the sockets underneath.
    pub fn background(&self) {
        self.inner.active.store(false, std::sync::atomic::Ordering::Release);
        let links = self.inner.links.lock();
        for link in links.values() {
            link.tell(line::phone::Event::Backgrounded);
        }
    }

    /// The app is in front again: connections still held are proved alive
    /// by a ping and their showings attached again with a full screen;
    /// closed ones are made anew (MB7). Returns at once — the pings are
    /// each computer's thread's to wait for, and the app calls this from its
    /// main thread.
    pub fn foreground(&self) {
        self.inner.active.store(true, std::sync::atomic::Ordering::Release);
        {
            let links = self.inner.links.lock();
            for link in links.values() {
                link.tell(line::phone::Event::Foreground);
            }
        }
        // Computers without a link yet.
        self.connect_all();
    }

    /// The network changed (MB7): every connection is made anew at once
    /// rather than trusted to a socket that may only look open, and a computer
    /// out of reach is tried now.
    pub fn network_changed(&self) {
        let links = self.inner.links.lock();
        for link in links.values() {
            link.tell(line::phone::Event::NetworkChanged);
        }
    }

    /// The tap on "Can't reach" (D250): the window's Try again — a try now,
    /// and the quick tries again. Pair again is [`pair`](Self::pair).
    pub fn retry_computer(&self, computer: String) {
        self.with_link(&computer, |link| link.tell(line::Event::TryNow { replace: false }.into()));
    }

    // ---------------------------------------------------------------- managing (MB-4)

    /// A new shell in the daemon's home, at this many cells (the phone's
    /// screen). Blocks for the answer; the session's id. A failure is told
    /// as a notice too: the interface has nothing to add to it.
    pub fn spawn(&self, computer: String, cols: u16, rows: u16) -> Result<u64, CoreError> {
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
        let answer = self.with_link_value(&computer, ComputerLink::client).map(|client| {
            client.map(|client| client.call_blocking(Call::Spawn(spawn), crate::computer::CONNECT_TIMEOUT))
        });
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
        self.inner.listener.notice(computer, Notice::SpawnFailed);
        Err(failed)
    }

    /// A name of the person's; `None` puts the automatic one back (P10).
    pub fn rename(&self, computer: String, session: u64, name: Option<String>) {
        self.inner.call(&computer, Call::Rename { session: SessionId(session), name }, Notice::RenameRefused);
    }

    /// Into the pinned section or out of it (D115): the row goes to the line
    /// between them — the end of the pinned, the start of the others — in
    /// the phone's order, and its daemon is told the flag. Not while the
    /// computer is not connected (D244).
    pub fn set_pinned(&self, computer: String, session: u64, pinned: bool) {
        let pin = sessions::Event::Pin(Key::new(computer, session), pinned);
        let effects = self.inner.lists.lock().apply(lists::Event::Sessions(pin));
        self.inner.lists_did(effects);
    }

    /// The row dragged to `index` of its computer's list — counted once it is
    /// taken out — into the section `pinned` names (S3, D115). The place is
    /// the phone's (D210); a pin is the session's, and its daemon is told.
    /// Across the line only while the computer is connected (D244): otherwise
    /// the row goes back to where it was.
    pub fn reorder(&self, computer: String, session: u64, index: u32, pinned: bool) {
        let place = sessions::Event::Place {
            key: Key::new(computer.clone(), session),
            index: index as usize,
            pinned,
            among: Some(computer),
        };
        let effects = self.inner.lists.lock().apply(lists::Event::Sessions(place));
        self.inner.lists_did(effects);
    }

    /// What Stop does to this session (S2): ask first when an agent ends
    /// with it, else end it. `None` when it is gone. A question: nothing
    /// is sent.
    pub fn stop_of(&self, computer: String, session: u64) -> Option<Stop> {
        self.inner.lists.lock().sessions().stop(&Key::new(computer, session)).map(Stop::from)
    }

    /// Ends this incarnation of the session (DM10) — the one `stop_of`
    /// named: a shell that replaced it meanwhile lives on.
    pub fn stop_session(&self, computer: String, session: u64, incarnation: u32) {
        self.with_link(&computer, |link| {
            link.send(Call::Kill { session: SessionId(session), incarnation, if_idle: false })
        });
    }

    /// The person looked at this session (P36): told once until its daemon
    /// answers.
    pub fn mark_seen(&self, computer: String, session: u64) {
        let looked = attention::Event::Looked(Key::new(computer, session));
        let effects = self.inner.lists.lock().apply(lists::Event::Attention(looked));
        self.inner.lists_did(effects);
    }
}

impl Core {
    /// Every stored computer without a link gets one, and is kept so. Not
    /// exported: the app says only that it is in front (`foreground`), which
    /// is this and more; the first `foreground` after `Core::new` is the
    /// start.
    pub(crate) fn connect_all(&self) {
        self.inner.active.store(true, std::sync::atomic::Ordering::Release);
        let computers: Vec<Fingerprint> =
            self.inner.stored.lock().computers.iter().filter_map(StoredComputer::fingerprint).collect();
        for computer in computers {
            self.connect_computer(computer);
        }
        self.inner.listener.computers_changed();
    }

    /// Runs `f` on the computer's link under `links`: `f` does not wait.
    pub(crate) fn with_link_value<T>(&self, computer: &str, f: impl FnOnce(&ComputerLink) -> T) -> Option<T> {
        let fingerprint = Fingerprint::parse(computer)?;
        let links = self.inner.links.lock();
        links.get(&fingerprint).map(f)
    }

    pub(crate) fn with_link(&self, computer: &str, f: impl FnOnce(&ComputerLink)) {
        let Some(fingerprint) = Fingerprint::parse(computer) else { return };
        let links = self.inner.links.lock();
        if let Some(link) = links.get(&fingerprint) {
            f(link);
        }
    }

    /// Something to tell the person (D91).
    pub(crate) fn notify(&self, computer: String, notice: Notice) {
        self.inner.listener.notice(computer, notice);
    }

    /// What the person typed or pasted: it goes to the pty and ends a
    /// selection, as on the desk (T5).
    pub(crate) fn input(&self, computer: &str, session: u64, event: InputEvent) {
        let incarnation = self.incarnation(computer, session);
        self.with_link(computer, |link| {
            link.select(SessionId(session), |showing| showing.selection = None);
            link.input(SessionId(session), incarnation, event);
        });
    }

    /// The incarnation input to this session is stamped with (PR12).
    pub(crate) fn incarnation(&self, computer: &str, session: u64) -> Option<u32> {
        self.inner.lists.lock().sessions().incarnation(&Key::new(computer, session))
    }

    /// The phone's identity, made at the first pairing (D126).
    fn identity(&self) -> Identity {
        // Made under the lock: two callers at once must not each make one.
        let (identity, write) = {
            let mut stored = self.inner.stored.lock();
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
    fn connect_computer(&self, fingerprint: Fingerprint) {
        if !self.inner.active.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        if self.inner.links.lock().contains_key(&fingerprint) {
            return;
        }
        let addrs: Vec<SocketAddr> = {
            let stored = self.inner.stored.lock();
            let Some(computer) = stored.computers.iter().find(|h| h.fingerprint() == Some(fingerprint)) else { return };
            computer.addrs.iter().filter_map(|a| a.parse().ok()).collect()
        };
        let identity = self.identity();
        let mut links = self.inner.links.lock();
        // Made meanwhile by another caller: that one stands.
        if links.contains_key(&fingerprint) {
            return;
        }
        links.insert(fingerprint, ComputerLink::start(fingerprint, addrs, identity, self.inner.clone()));
    }

    fn disconnect_computer(&self, fingerprint: Fingerprint) {
        let link = self.inner.links.lock().remove(&fingerprint);
        if let Some(link) = link {
            link.stop();
        }
    }
}

/// The lines end with the core. The app's core lives as long as its
/// process, so this is for whoever makes a second one on the same store — a
/// test — whose lines must not race the first's. There is no exported
/// `stop`: nothing in the app would call it (the background is
/// `background`, which keeps lines for the grace).
impl Drop for Core {
    fn drop(&mut self) {
        self.inner.active.store(false, std::sync::atomic::Ordering::Release);
        let links: Vec<ComputerLink> = self.inner.links.lock().drain().map(|(_, l)| l).collect();
        for link in links {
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
    pub(crate) fn snapshot(&self, stored: &parking_lot::MutexGuard<'_, Stored>) -> Option<Snapshot> {
        let bytes = stored.bytes()?;
        let number = self.made.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        Some(Snapshot { number, bytes })
    }

    /// Hands the bytes to the interface's storage with `stored` let go:
    /// a reader of the state — `dictation_computer` on the main thread — does
    /// not wait for a Keystore cipher. Bytes older than ones already
    /// written are dropped: the newer state has landed, and a late writer
    /// would put the older one back.
    pub(crate) fn write(&self, snapshot: Option<Snapshot>) {
        let Some(Snapshot { number, bytes }) = snapshot else { return };
        let mut written = self.written.lock();
        if number < *written {
            return;
        }
        self.storage.save(bytes);
        *written = number;
    }

    /// The name a computer gives itself replaces the one it was paired
    /// under, and is remembered for when it is away (D218). Told by the
    /// computer's thread, never from inside a callback of the interface.
    pub(crate) fn named(&self, computer: &str, name: &str) {
        let write = {
            let mut stored = self.stored.lock();
            let Some(kept) = stored.computers.iter_mut().find(|h| h.fingerprint == computer) else { return };
            if kept.name == name {
                return;
            }
            kept.name = name.to_string();
            self.snapshot(&stored)
        };
        self.write(write);
    }

    /// The line to `computer` serves, or no longer does: pins and "seen" wait
    /// for it (D244).
    pub(crate) fn online(&self, computer: &str, online: bool) {
        self.lists_take(lists::Event::Online(computer.to_string(), online));
    }

    /// `computer`'s daemon as `Subscribe` answered (D259).
    pub(crate) fn synced(&self, computer: &str, state: DaemonState) {
        self.lists_take(lists::Event::Synced(computer.to_string(), state));
    }

    /// An update of `computer`'s list.
    pub(crate) fn updated(&self, computer: &str, update: Update) {
        self.lists_take(lists::Event::Update(computer.to_string(), update));
    }

    /// One event of the lists, under their lock; its effects after it.
    fn lists_take(&self, event: lists::Event<Key>) {
        let effects = self.lists.lock().apply(event);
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
                sessions::Effect::SetPinned { key: Key { computer, id }, pinned } => {
                    self.call(&computer, Call::SetPinned { session: SessionId(id), pinned }, Notice::PinRefused)
                }
                sessions::Effect::Rows(computer) | sessions::Effect::Refused(computer) => {
                    if !changed.contains(&computer) {
                        changed.push(computer);
                    }
                }
                sessions::Effect::OrderChanged => order = true,
                // Every move of a row comes with `Rows` of its computer,
                // which redraws it in the order of now (`Arranged`'s doc).
                sessions::Effect::Arranged => {}
            }
        }
        if order {
            let order = self.take_order();
            self.keep_order(order);
        }
        for computer in changed {
            self.listener.sessions_changed(computer);
        }
        for effect in notes {
            match effect {
                attention::Effect::Note(key, ask) => {
                    let name = self.lists.lock().sessions().get(&key).map(|s| s.name.clone());
                    let Key { computer, id: session } = key;
                    let dot = match ask {
                        Ask::Waiting => AgentDot::Waiting,
                        Ask::Done => AgentDot::Done,
                    };
                    self.listener.attention(computer, session, name.unwrap_or_default(), dot);
                }
                attention::Effect::Retract(Key { computer, id }) => self.listener.attention_gone(computer, id),
                attention::Effect::MarkSeen(Key { computer, id }) => {
                    self.send(&computer, Call::MarkSeen { session: SessionId(id) })
                }
            }
        }
    }

    /// The person's order as `lists` has it now, numbered under their lock:
    /// numbers then follow the order of the copies.
    fn take_order(&self) -> (u64, Order<Key>) {
        let lists = self.lists.lock();
        let number = self.order_taken.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        (number, lists.sessions().order().clone())
    }

    /// A copy of the order into `stored` and the blob, unless one taken
    /// after it is there already: the late thread would put an older
    /// order back.
    fn keep_order(&self, (number, order): (u64, Order<Key>)) {
        let write = {
            let mut stored = self.stored.lock();
            if number < self.order_kept.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            self.order_kept.store(number, std::sync::atomic::Ordering::Relaxed);
            stored.order = order;
            self.snapshot(&stored)
        };
        self.write(write);
    }

    fn send(&self, computer: &str, call: Call) {
        let Some(fingerprint) = Fingerprint::parse(computer) else { return };
        let client = self.links.lock().get(&fingerprint).and_then(ComputerLink::client);
        if let Some(client) = client {
            client.send(call);
        }
    }

    /// A call whose refusal is `refused`, told; its success needs no
    /// answer.
    fn call(&self, computer: &str, call: Call, refused: Notice) {
        let Some(fingerprint) = Fingerprint::parse(computer) else { return };
        let client = self.links.lock().get(&fingerprint).and_then(ComputerLink::client);
        let (listener, computer) = (self.listener.clone(), computer.to_string());
        if let Some(client) = client {
            client.request_with(call, move |result| {
                if let CallResult::Error(error) = result {
                    tracing::warn!("refused: {error}");
                    listener.notice(computer, Notice::refused(&error, refused));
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

/// Where one step up or down takes a row (S3): a screen reader's Move up
/// and Move down. `None`: no step that way, and no action to offer.
#[uniffi::export]
pub fn step_row(rows: Vec<ShownRow>, moving: u64, up: bool) -> Option<Slot> {
    let rows: Vec<(u64, bool)> = rows.iter().map(|r| (r.id, r.pinned)).collect();
    sessions::step(&rows, &moving, up).map(|(index, pinned)| Slot { index: index as u32, pinned })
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Deaf;
    impl Listener for Deaf {
        fn computers_changed(&self) {}
        fn sessions_changed(&self, _: String) {}
        fn screen_changed(&self, _: String, _: u64) {}
        fn settings_changed(&self, _: String) {}
        fn notice(&self, _: String, _: Notice) {}
        fn attention(&self, _: String, _: u64, _: String, _: AgentDot) {}
        fn attention_gone(&self, _: String, _: u64) {}
        fn dictation_done(&self, _: String, _: u64, _: String, _: bool, _: Option<Notice>, _: Option<String>) {}
    }

    /// Two threads both saw the order change, and the one that copied it
    /// first reaches `stored` last: the later copy stays, in memory and in
    /// the blob.
    #[test]
    fn an_older_copy_of_the_order_does_not_land_last() {
        let storage: Arc<crate::store::MemoryStorage> = Arc::default();
        let core = Core::new(storage.clone(), Arc::new(Deaf), "Pixel 8".into());
        let inner = &core.inner;
        let restore = |keys: Vec<Key>| {
            let _ = inner.lists.lock().apply(lists::Event::Sessions(sessions::Event::Restore(Order::new(keys))));
        };
        restore(vec![Key::new("a", 1)]);
        let older = inner.take_order();
        restore(vec![Key::new("a", 2), Key::new("a", 1)]);
        let newer = inner.take_order();
        let now = newer.1.clone();
        inner.keep_order(newer);
        inner.keep_order(older);
        assert_eq!(inner.stored.lock().order, now);
        let kept = Stored::load(crate::store::MemoryStorage::with(storage.bytes().expect("written")).as_ref());
        assert_eq!(kept.order, now);
    }
}
