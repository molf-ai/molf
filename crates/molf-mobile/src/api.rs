//! What Kotlin sees of the core (MB1): one `Core`, and two callback
//! interfaces — where the state is kept and who is told when something
//! changed. Here: the hosts, their lifetime with the app's, and managing
//! sessions. A showing's screen and keys are `terminal.rs`, dictation is
//! `dictation.rs`, the records they hand out `types.rs`.

use std::{collections::HashMap, net::SocketAddr, sync::Arc};

use molf_client::Client;
use molf_core::{
    activity::{Refused, Voice},
    attention::{self, Ask},
    link, lists,
    order::Order,
    provider::{Candidate, Capability},
    sessions,
};
use molf_proto::{Call, CallResult, DaemonState, InputEvent, SessionId, Update};
use molf_tls::{Fingerprint, Identity, PairingLink};
use parking_lot::Mutex;

use crate::{
    activity::{ActivityAct, ActivityEntry, Feed, Then, Told},
    host::{HostLink, connect_first},
    pictures::Carrier,
    store::{Storage, Stored, StoredHost},
    types::*,
};

/// Every host's sessions as one list, and what their agents ask (D249,
/// D259): the core's, as the window holds them too, under one lock. Their
/// effects are carried out after it is let go.
pub(crate) type Lists = lists::Lists<Key>;

/// The phone's name of a session, by which the lists know it.
pub(crate) type Key = crate::types::SessionId;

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
    /// The Activity list changed (D342): every entry, most urgent first.
    /// Told from several threads: one with a `revision` lower than the
    /// last taken is older, and is dropped.
    fn activity_changed(&self, revision: u64, entries: Vec<ActivityEntry>);
    /// An entry to pop up once, as a Snackbar: news, a refusal, a failure
    /// the person caused just now. One that is also listed stays there
    /// after the Snackbar goes.
    fn toast(&self, entry: ActivityEntry);
    /// An agent waits for an answer or has finished, unseen, or a program
    /// asked for a notification (MB9): the interface posts one per session,
    /// replaced. One of `agent` — what it needs and in its own words (D299)
    /// — and `notice` — the program's words (D300) — says what about.
    /// `host_name` names the session's computer only while the phone knows
    /// several (D157, D258): with one, it says nothing
    /// the person does not know.
    fn attention(
        &self,
        host: String,
        session: u64,
        name: String,
        host_name: Option<String>,
        agent: Option<AgentRow>,
        notice: Option<NoticeRow>,
    );
    /// The person looked, or the agent moved on: the note is taken back.
    fn attention_gone(&self, host: String, session: u64);
    /// A dictation ended (MB12): `text` recognised, or empty when nothing
    /// was; `delivered` is whether it went into its session — otherwise
    /// the text is the interface's to keep in the clipboard. What to tell
    /// the person comes as a `toast`, naming the host that heard it.
    fn dictation_done(&self, host: String, session: u64, text: String, delivered: bool);
    /// A Stop found `program` running in the session (S2, D302) — empty
    /// when the daemon could not read its name: the interface asks the
    /// person, and a yes is `stop_session` of this `incarnation`.
    fn stop_asked(&self, host: String, session: u64, incarnation: u32, program: String);
    /// A picture some shown screen names came whole (MB15, D364): `png` is
    /// the file, and the interface makes its own copy of it — a bitmap —
    /// off the thread it is told on, each side reduced by `reduction`, a
    /// power of two. It answers `picture_decoded` or `picture_undecodable`
    /// with the same `picture`: the copy's number, by which a screen's
    /// pictures name it from then on (`PictureWhat::Here`).
    fn picture_arrived(&self, picture: u64, png: Vec<u8>, reduction: u32);
    /// No screen will name the copy `picture` again: the interface frees
    /// it. Told of a copy still being made, the copy is freed when made.
    fn picture_dropped(&self, picture: u64);
    /// What the viewer draws of the picture opened in it moved (MB16):
    /// `picture_viewed()` has it — the picture, or `None`: the core
    /// closed the viewer, or was told to. The core's word is the only
    /// one on whether a picture is opened; the interface keeps none of
    /// its own. Said by the thread of the picture's host, and by the
    /// caller's when that host has none: read `picture_viewed()` and keep
    /// the answer in one step, or the older of two words may be kept.
    fn picture_view_changed(&self);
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
    /// The number of the last copy of the order taken out of `lists`,
    /// counted under `lists`; and of the one last put into `stored`,
    /// changed under `stored`. The two locks are never held together, so
    /// two threads that both saw the order change may reach `stored` in
    /// either order: the copy taken later wins, the earlier one is dropped.
    order_taken: std::sync::atomic::AtomicU64,
    order_kept: std::sync::atomic::AtomicU64,
    links: Mutex<HashMap<Fingerprint, HostLink>>,
    /// Whether the app is in front: a line is started only then (MB7). One
    /// already running keeps its connection for the grace on its own.
    active: std::sync::atomic::AtomicBool,
    /// When to tell the hosts the person is at this phone (D300).
    presence: Mutex<molf_core::presence::Presence<Fingerprint>>,
    /// The session on the screen, kept while the app is in the background,
    /// when nothing is in front of the person.
    pub(crate) showing: Mutex<Option<Key>>,
    /// The recording under way: its target, and the PCM so far (MB12).
    pub(crate) dictation: Mutex<Option<crate::dictation::Dictation>>,
    /// What the phone tells the person beside a terminal, and the batches
    /// of files behind it (D342). Taken alone, like the three above, and
    /// let go before the interface is told.
    pub(crate) feed: Mutex<Feed>,
    /// Held by the batch of files being sent: the next waits for it.
    pub(crate) files_lane: Mutex<()>,
    /// The pictures of the screens shown (MB15), under a lock of their
    /// own: a leaf, taken alone or under a link's model, never over
    /// anything (`Carrier`).
    pub(crate) pictures: Arc<Carrier>,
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
        let pictures = Carrier::new(stored.show_images.unwrap_or(crate::pictures::SHOWN), listener.clone());
        Arc::new(Self {
            inner: Arc::new(Inner {
                pictures: Arc::new(pictures),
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
                presence: Mutex::new(Default::default()),
                showing: Mutex::new(None),
                dictation: Mutex::new(None),
                feed: Mutex::new(Feed::default()),
                files_lane: Mutex::new(()),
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

    pub fn hosts(&self) -> Vec<HostInfo> {
        // What the links know is read first and `links` let go before
        // `stored` is taken: the two are never held together (see `Inner`).
        type Live = (Option<String>, HostStatus, Candidate<()>);
        let live: HashMap<Fingerprint, Live> = {
            let links = self.inner.links.lock();
            links.iter().map(|(fp, link)| (*fp, (link.name(), link.status(), link.candidate(())))).collect()
        };
        // How many sessions each has, and how many agents wait unseen.
        let counts: HashMap<String, (usize, usize)> = {
            let lists = self.inner.lists.lock();
            live.keys()
                .map(|fp| {
                    let host = fp.to_string();
                    let all = lists.sessions().of(&host);
                    let waiting = all.iter().filter(|s| attention::mark(s) == Some(attention::Mark::Waiting)).count();
                    (fp.to_string(), (all.len(), waiting))
                })
                .collect()
        };
        // A read only: the interface asks this from inside its callbacks,
        // and a write of the blob from here would call it back once more —
        // a callback inside a callback on the core's thread, which the JVM
        // aborts on. The name is remembered where it arrives (`Inner::named`).
        let (stored, voice_host) = {
            let stored = self.inner.stored.lock();
            (stored.hosts.clone(), stored.voice_host.clone())
        };
        stored
            .into_iter()
            .map(|host| {
                let link = host.fingerprint().and_then(|fp| live.get(&fp));
                let status = link.map_or(HostStatus::NO_LINK, |(_, status, _)| *status);
                let (sessions, waiting) = counts.get(&host.fingerprint).copied().unwrap_or_default();
                // The name a host gives itself (D218), live or as last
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

    /// A host's sessions in the person's order (D210).
    pub fn sessions(&self, host: String) -> Vec<SessionRow> {
        let home = self.with_link_value(&host, HostLink::home).flatten();
        let lists = self.inner.lists.lock();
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
        let known = self.inner.stored.lock().hosts.iter().any(|h| h.fingerprint == id);
        // A daemon that no longer lets this phone in (D250) wants the
        // secret again: Pair again is a pairing, not new addresses.
        let not_paired = self.with_link_value(&id, HostLink::status).is_some_and(|s| s.reason == HostReason::NotPaired);
        if known && !not_paired {
            let write = {
                let mut stored = self.inner.stored.lock();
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
            let mut stored = self.inner.stored.lock();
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
        // link for every stored host, and would start this one again.
        let write = {
            let mut stored = self.inner.stored.lock();
            stored.hosts.retain(|h| h.fingerprint != host);
            // Runs on named it: a choice of a host the phone no longer
            // has would leave dictation with nobody, everywhere, for good.
            // Back to Automatic.
            if stored.voice_host.as_deref() == Some(host.as_str()) {
                stored.voice_host = None;
            }
            self.inner.snapshot(&stored)
        };
        self.inner.write(write);
        self.disconnect_host(fingerprint);
        // Its pictures go with it: the keys of a daemon paired again are
        // counted anew.
        self.inner.pictures.act(|pictures, now| pictures.forget(fingerprint, now));
        self.inner.activity(|feed| feed.forget_host(&host));
        let effects = self.inner.lists.lock().apply(lists::Event::Dropped(host.clone()));
        // Its notes go with it.
        self.inner.lists_did(effects);
        self.inner.listener.hosts_changed();
    }

    /// The host home shows (D149), by fingerprint: `wanted` while it
    /// is paired, else the one kept, else the first host. `None` only
    /// while nothing is paired. A read only — the interface asks it from
    /// inside its callbacks; it keeps what it shows with
    /// [`set_current`](Self::set_current).
    pub fn current(&self, wanted: Option<String>) -> Option<String> {
        let (kept, hosts) = {
            let stored = self.inner.stored.lock();
            (stored.current.clone(), stored.hosts.iter().map(|h| h.fingerprint.clone()).collect::<Vec<_>>())
        };
        crate::types::current(wanted, kept, &hosts)
    }

    /// The host home shows now, kept for the next launch.
    pub fn set_current(&self, host: String) {
        let write = {
            let mut stored = self.inner.stored.lock();
            if stored.current.as_ref() == Some(&host) {
                return;
            }
            stored.current = Some(host);
            self.inner.snapshot(&stored)
        };
        self.inner.write(write);
    }

    /// The app went to the background (MB7, D126): every showing is
    /// detached now, and each link keeps its connection for the grace — a
    /// quick return needs no handshake — then lets it go, before Android
    /// kills the sockets underneath.
    pub fn background(&self) {
        self.inner.active.store(false, std::sync::atomic::Ordering::Release);
        {
            let links = self.inner.links.lock();
            for link in links.values() {
                link.tell(link::phone::Event::Backgrounded);
            }
        }
        // Nothing on the screen is in front of the person now.
        self.inner.front(None);
    }

    /// The app is in front again: connections still held are proved alive
    /// by a ping and their showings attached again with a full screen;
    /// closed ones are made anew (MB7). Returns at once — the pings are
    /// each host's thread's to wait for, and the app calls this from its
    /// main thread.
    pub fn foreground(&self) {
        self.inner.active.store(true, std::sync::atomic::Ordering::Release);
        {
            let links = self.inner.links.lock();
            for link in links.values() {
                link.tell(link::phone::Event::Foreground);
            }
        }
        self.connect_all();
        // In front again: pictures scrolled away from are worth keeping.
        self.inner.pictures.act(|pictures, now| pictures.trimmed(false, now));
        self.inner.person_here();
        let showing = self.inner.showing.lock().clone();
        self.inner.front(showing);
    }

    /// The network changed (MB7): every connection is made anew at once
    /// rather than trusted to a socket that may only look open, and a host
    /// out of reach is tried now.
    pub fn network_changed(&self) {
        let links = self.inner.links.lock();
        for link in links.values() {
            link.tell(link::phone::Event::NetworkChanged);
        }
    }

    /// The tap on "Can't reach" (D250): the window's Try again — a try now,
    /// and the quick tries again. Pair again is [`pair`](Self::pair).
    pub fn retry_host(&self, host: String) {
        self.with_link(&host, |link| link.tell(link::Event::TryNow { replace: false }.into()));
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
        };
        // The connection is taken out first: the answer is waited for with
        // no lock of the core held.
        let answer = self
            .with_link_value(&host, HostLink::client)
            .map(|client| client.map(|client| client.call_blocking(Call::Spawn(spawn), crate::host::CONNECT_TIMEOUT)));
        let failed = match answer {
            Some(Some(CallResult::Spawned { session })) => return Ok(session.id.0),
            None => {
                tracing::warn!("spawn: no such host");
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
        self.inner.say(crate::activity::refusal(Refused::Spawn));
        Err(failed)
    }

    /// A name of the person's; `None` puts the automatic one back (P10).
    pub fn rename(&self, host: String, session: u64, name: Option<String>) {
        self.inner.call(&host, Call::Rename { session: SessionId(session), name }, Refused::Rename);
    }

    /// The row dragged to `index` of its host's list, counted once it is
    /// taken out (S3). The place is the phone's (D210): its daemon is told
    /// nothing.
    pub fn reorder(&self, host: String, session: u64, index: u32) {
        let place =
            sessions::Event::Place { key: Key::new(host.clone(), session), index: index as usize, among: Some(host) };
        let effects = self.inner.lists.lock().apply(lists::Event::Sessions(place));
        self.inner.lists_did(effects);
    }

    /// Stop (S2, D302): a shell at its prompt ends at once; with a program
    /// running the daemon refuses, naming it, and `Listener::stop_asked`
    /// hands the question to the interface. The daemon checks, not the
    /// phone: it knows what runs at the moment it would end it. Nothing
    /// for a session gone.
    pub fn stop(&self, host: String, session: u64) {
        let Some(incarnation) = self.inner.lists.lock().sessions().incarnation(&Key::new(host.clone(), session)) else {
            return;
        };
        let Some(fingerprint) = Fingerprint::parse(&host) else { return };
        let Some(client) = self.inner.links.lock().get(&fingerprint).and_then(HostLink::client) else { return };
        let inner = self.inner.clone();
        let call = Call::Kill { session: SessionId(session), incarnation, if_idle: true };
        client.request_with(call, move |result| {
            let CallResult::Error(error) = result else { return };
            match sessions::stop_refused(&error) {
                Some(program) => inner.listener.stop_asked(host, session, incarnation, program),
                None => {
                    tracing::warn!("stop refused: {error}");
                    inner.say(crate::activity::refusal(crate::activity::refused(&error, Refused::Stop)));
                }
            }
        });
    }

    /// Ends this incarnation of the session (DM10), whatever runs there —
    /// the one the person was asked about: a shell that replaced it
    /// meanwhile lives on.
    pub fn stop_session(&self, host: String, session: u64, incarnation: u32) {
        self.with_link(&host, |link| {
            link.send(Call::Kill { session: SessionId(session), incarnation, if_idle: false })
        });
    }

    /// Every Activity entry, most urgent first (D342): what the interface
    /// draws before the first `activity_changed`.
    pub fn activity(&self) -> Vec<ActivityEntry> {
        let list = self.inner.feed.lock().list();
        self.inner.shown(&list)
    }

    /// A button of Activity entry `seq`: Try now, Retry, Stop, a cross.
    /// Pair again is the interface's own — the pairing screen.
    pub fn act(&self, seq: u64, act: ActivityAct) {
        match self.inner.activity(|feed| feed.act(seq, act)) {
            Some(Then::Send(batch)) => self.inner.send_batch(batch),
            Some(Then::TryHost(host)) => self.retry_host(host),
            None => {}
        }
    }

    /// The person looked at this session (P36): told once until its daemon
    /// answers.
    pub fn mark_seen(&self, host: String, session: u64) {
        self.inner.person_here();
        let looked = attention::Event::Looked(Key::new(host, session));
        let effects = self.inner.lists.lock().apply(lists::Event::Attention(looked));
        self.inner.lists_did(effects);
    }
}

impl Core {
    /// Every stored host without a link gets one, and is kept so. Not
    /// exported: the app says only that it is in front (`foreground`), which
    /// is this and more; the first `foreground` after `Core::new` is the
    /// start.
    pub(crate) fn connect_all(&self) {
        self.inner.active.store(true, std::sync::atomic::Ordering::Release);
        let hosts: Vec<Fingerprint> =
            self.inner.stored.lock().hosts.iter().filter_map(StoredHost::fingerprint).collect();
        for host in hosts {
            self.connect_host(host);
        }
        self.inner.listener.hosts_changed();
    }

    pub(crate) fn with_link_value<T>(&self, host: &str, f: impl FnOnce(&HostLink) -> T) -> Option<T> {
        self.inner.with_link_value(host, f)
    }

    pub(crate) fn with_link(&self, host: &str, f: impl FnOnce(&HostLink)) {
        self.inner.with_link_value(host, f);
    }

    /// A call the daemon refused, said to the person (D91).
    pub(crate) fn refused(&self, refused: Refused) {
        self.inner.say(crate::activity::refusal(refused));
    }

    /// What the person typed or pasted: it goes to the pty and ends a
    /// selection, as on the desk (T5).
    pub(crate) fn input(&self, host: &str, session: u64, event: InputEvent) {
        self.inner.input(host, session, event);
    }

    /// The incarnation input to this session is stamped with (PR12).
    pub(crate) fn incarnation(&self, host: &str, session: u64) -> Option<u32> {
        self.inner.incarnation(host, session)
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
    /// the other (see `Inner::lists`); a link made meanwhile by another
    /// caller is checked for again under `links`.
    fn connect_host(&self, fingerprint: Fingerprint) {
        if !self.inner.active.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        if self.inner.links.lock().contains_key(&fingerprint) {
            return;
        }
        let addrs: Vec<SocketAddr> = {
            let stored = self.inner.stored.lock();
            let Some(host) = stored.hosts.iter().find(|h| h.fingerprint() == Some(fingerprint)) else { return };
            host.addrs.iter().filter_map(|a| a.parse().ok()).collect()
        };
        let identity = self.identity();
        let mut links = self.inner.links.lock();
        // Made meanwhile by another caller: that one stands.
        if links.contains_key(&fingerprint) {
            return;
        }
        links.insert(fingerprint, HostLink::start(fingerprint, addrs, identity, self.inner.clone()));
    }

    fn disconnect_host(&self, fingerprint: Fingerprint) {
        let link = self.inner.links.lock().remove(&fingerprint);
        if let Some(link) = link {
            link.stop();
        }
    }
}

/// The links end with the core. The app's core lives as long as its
/// process, so this is for whoever makes a second one on the same store — a
/// test — whose lines must not race the first's. There is no exported
/// `stop`: nothing in the app would call it (the background is
/// `background`, which keeps lines for the grace).
impl Drop for Core {
    fn drop(&mut self) {
        self.inner.active.store(false, std::sync::atomic::Ordering::Release);
        let links: Vec<HostLink> = self.inner.links.lock().drain().map(|(_, l)| l).collect();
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
    /// Runs `f` on the host's link under `links`: `f` does not wait.
    pub(crate) fn with_link_value<T>(&self, host: &str, f: impl FnOnce(&HostLink) -> T) -> Option<T> {
        let fingerprint = Fingerprint::parse(host)?;
        let links = self.links.lock();
        links.get(&fingerprint).map(f)
    }

    /// The person's switch for pictures moved (`Core::set_show_images`):
    /// the store hears it, and every host's thread looks at what its
    /// screens wait for now.
    pub(crate) fn pictures_shown(&self, shown: bool) {
        self.pictures.act(|pictures, now| pictures.set_shown(shown, now));
        for link in self.links.lock().values() {
            link.pictures_moved();
        }
    }

    /// The connection to `host`, while its link serves.
    pub(crate) fn client(&self, host: &str) -> Option<Arc<Client>> {
        self.with_link_value(host, HostLink::client).flatten()
    }

    /// What the person typed or pasted, or what the phone pastes for them:
    /// it goes to the pty and ends a selection, as on the desk (T5).
    pub(crate) fn input(self: &Arc<Self>, host: &str, session: u64, event: InputEvent) {
        self.person_here();
        // Typing into it is looking at it (S10), as on the desk.
        let looked = attention::Event::Looked(Key::new(host, session));
        let effects = self.lists.lock().apply(lists::Event::Attention(looked));
        self.lists_did(effects);
        let incarnation = self.incarnation(host, session);
        self.with_link_value(host, |link| {
            link.select(SessionId(session), |showing| showing.selection = None);
            link.input(SessionId(session), incarnation, event);
        });
    }

    /// The incarnation input to this session is stamped with (PR12).
    pub(crate) fn incarnation(&self, host: &str, session: u64) -> Option<u32> {
        self.lists.lock().sessions().incarnation(&Key::new(host, session))
    }

    /// `f` on the Activity feed, and the interface told what changed once
    /// the feed is let go.
    pub(crate) fn activity<T>(&self, f: impl FnOnce(&mut Feed) -> T) -> T {
        let (out, told) = self.feed.lock().change(f);
        self.tell(told);
        out
    }

    /// Something said once: a toast (D342).
    pub(crate) fn say(&self, entry: crate::activity::Entry) {
        self.activity(|feed| feed.say(entry));
    }

    /// How a dictation heard by `host` ended, said once.
    pub(crate) fn said_of_voice(&self, host: &str, voice: Voice) {
        self.say(crate::activity::voice(host, voice));
    }

    /// The feed's news, told: the list under its number, then the toasts.
    fn tell(&self, told: Told) {
        if let Some((revision, list)) = told.list {
            self.listener.activity_changed(revision, self.shown(&list));
        }
        for toast in self.shown(&told.toasts) {
            self.listener.toast(toast);
        }
    }

    /// Entries as the interface draws them, with the names of their hosts
    /// and sessions. `links`, `stored` and `lists` are taken one at a time.
    pub(crate) fn shown(&self, entries: &[crate::activity::Entry]) -> Vec<ActivityEntry> {
        let host_name = |host: &str| {
            let live = Fingerprint::parse(host).and_then(|fp| self.links.lock().get(&fp).and_then(HostLink::name));
            live.or_else(|| self.stored.lock().hosts.iter().find(|h| h.fingerprint == host).map(|h| h.name.clone()))
        };
        let session_name =
            |key: &Key| self.lists.lock().sessions().get(key).map(|s| s.name.clone()).filter(|n| !n.is_empty());
        entries.iter().filter_map(|entry| crate::activity::shown(entry, host_name, session_name)).collect()
    }

    /// The state as it stands, to be written once `stored` is let go. The
    /// guard is asked for so the number is taken under the lock: numbers
    /// then follow the order of the changes.
    pub(crate) fn snapshot(&self, stored: &parking_lot::MutexGuard<'_, Stored>) -> Option<Snapshot> {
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
        let mut written = self.written.lock();
        if number < *written {
            return;
        }
        self.storage.save(bytes);
        *written = number;
    }

    /// The name a host gives itself replaces the one it was paired
    /// under, and is remembered for when it is away (D218). Told by the
    /// host's thread, never from inside a callback of the interface.
    pub(crate) fn named(&self, host: &str, name: &str) {
        let write = {
            let mut stored = self.stored.lock();
            let Some(kept) = stored.hosts.iter_mut().find(|h| h.fingerprint == host) else { return };
            if kept.name == name {
                return;
            }
            kept.name = name.to_string();
            self.snapshot(&stored)
        };
        self.write(write);
    }

    /// `host`'s name — its own, live, else the one remembered (D218) — while
    /// the phone knows more than one host (D258); `None` with one. `links`
    /// is let go before `stored` is taken (see `Core::hosts`).
    pub(crate) fn named_among_several(&self, host: &str) -> Option<String> {
        let live = Fingerprint::parse(host).and_then(|fp| self.links.lock().get(&fp).and_then(HostLink::name));
        let stored = self.stored.lock();
        if stored.hosts.len() < 2 {
            return None;
        }
        stored.hosts.iter().find(|h| h.fingerprint == host).map(|h| live.unwrap_or_else(|| h.name.clone()))
    }

    /// The link to `host` serves, or no longer does: "seen" waits for it
    /// (D244).
    pub(crate) fn online(self: &Arc<Self>, host: &str, online: bool) {
        self.lists_take(lists::Event::Online(host.to_string(), online));
    }

    /// `host`'s daemon as `Subscribe` answered (D259).
    pub(crate) fn synced(self: &Arc<Self>, host: &str, state: DaemonState) {
        self.lists_take(lists::Event::Synced(host.to_string(), state));
        // The app came to the front before this link did (D300).
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        if self.presence.lock().online(fingerprint, std::time::Instant::now()) {
            self.send(host, Call::Active);
        }
    }

    /// The session in front of the person on the phone's screen, or none:
    /// what arrives there is seen, not a note (S10).
    pub(crate) fn front(self: &Arc<Self>, key: Option<Key>) {
        self.lists_take(lists::Event::Attention(attention::Event::Front(key)));
    }

    /// An update of `host`'s list.
    pub(crate) fn updated(self: &Arc<Self>, host: &str, update: Update) {
        // Another device is the one: the next touch here says so at once,
        // not half a minute after the last time it did (D300).
        if let Update::Presence { notify: false } = update
            && let Some(fingerprint) = Fingerprint::parse(host)
        {
            self.presence.lock().forget(&fingerprint);
        }
        self.lists_take(lists::Event::Update(host.to_string(), update));
    }

    /// One event of the lists, under their lock; its effects after it.
    fn lists_take(self: &Arc<Self>, event: lists::Event<Key>) {
        let effects = self.lists.lock().apply(event);
        self.lists_did(effects);
    }

    /// What the list and the attention said, carried out with no lock of
    /// the core held: the list's first, then the attention's.
    pub(crate) fn lists_did(self: &Arc<Self>, effects: Vec<lists::Effect<Key>>) {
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
                sessions::Effect::Rows(host) => {
                    if !changed.contains(&host) {
                        changed.push(host);
                    }
                }
                sessions::Effect::OrderChanged => order = true,
                // Every move of a row comes with `Rows` of its host,
                // which redraws it in the order of now (`Arranged`'s doc).
                sessions::Effect::Arranged => {}
            }
        }
        if order {
            let order = self.take_order();
            self.keep_order(order);
        }
        for host in changed {
            self.listener.sessions_changed(host);
        }
        for effect in notes {
            match effect {
                attention::Effect::Note(key, ask) => {
                    let (name, agent, notice) = {
                        let lists = self.lists.lock();
                        let session = lists.sessions().get(&key);
                        let name = session.map(|s| s.name.clone()).unwrap_or_default();
                        match ask {
                            Ask::Notice => (name, None, session.and_then(|s| s.notice.as_deref()).map(NoticeRow::from)),
                            _ => (name, session.and_then(|s| s.agent.as_ref()).map(AgentRow::from), None),
                        }
                    };
                    // About what stands now; gone by now leaves nothing to say.
                    if agent.is_none() && notice.is_none() {
                        continue;
                    }
                    let Key { host, id: session } = key;
                    let host_name = self.named_among_several(&host);
                    self.listener.attention(host, session, name, host_name, agent, notice);
                }
                attention::Effect::Retract(Key { host, id }) => self.listener.attention_gone(host, id),
                attention::Effect::MarkSeen(Key { host, id }) => {
                    self.send(&host, Call::MarkSeen { session: SessionId(id) })
                }
                // A thread per wait: they are a person's worth of requests,
                // and a core gone by then hears nothing.
                attention::Effect::Wait(key, wait) => {
                    let inner = Arc::downgrade(self);
                    let _ = std::thread::Builder::new().name("note".into()).spawn(move || {
                        std::thread::sleep(attention::DELAY);
                        if let Some(inner) = inner.upgrade() {
                            inner.lists_take(lists::Event::Attention(attention::Event::Due(key, wait)));
                        }
                    });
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

    /// The person is at this phone (D300): the hosts it reaches hear so,
    /// as `molf_core::presence` paces it.
    pub(crate) fn person_here(&self) {
        let clients: Vec<_> = {
            let links = self.links.lock();
            let online: Vec<(Fingerprint, Arc<Client>)> =
                links.iter().filter_map(|(fp, link)| Some((*fp, link.client()?))).collect();
            let told = self.presence.lock().here(std::time::Instant::now(), online.iter().map(|(fp, _)| *fp));
            online.into_iter().filter(|(fp, _)| told.contains(fp)).map(|(_, client)| client).collect()
        };
        for client in clients {
            client.send(Call::Active);
        }
    }

    fn send(&self, host: &str, call: Call) {
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        let client = self.links.lock().get(&fingerprint).and_then(HostLink::client);
        if let Some(client) = client {
            client.send(call);
        }
    }

    /// A call whose refusal is `refused`, told; its success needs no
    /// answer.
    fn call(self: &Arc<Self>, host: &str, call: Call, refused: Refused) {
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        let client = self.links.lock().get(&fingerprint).and_then(HostLink::client);
        let inner = self.clone();
        if let Some(client) = client {
            client.request_with(call, move |result| {
                if let CallResult::Error(error) = result {
                    tracing::warn!("refused: {error}");
                    inner.say(crate::activity::refusal(crate::activity::refused(&error, refused)));
                }
            });
        }
    }

    /// How `host` stands now, in the Activity list.
    pub(crate) fn link_entry(&self, host: &str, entry: Option<crate::activity::Entry>) {
        self.activity(|feed| feed.link(host, entry));
    }
}

/// Where a row carried across the list stands while it is carried (S3):
/// `molf_core`'s rule over the rows as shown, asked when what the row is
/// over changes — not on every frame of the gesture. `None`: it stays.
/// `rows` are the ids as shown; the carried row goes before `over`, or
/// after it with `after`; the answer is its index with it taken out.
#[uniffi::export]
pub fn carry(rows: Vec<u64>, moving: u64, over: u64, after: bool) -> Option<u32> {
    sessions::carry(&rows, &moving, &over, after).map(|index| index as u32)
}

/// Where one step up or down takes a row (S3): a screen reader's Move up
/// and Move down. `None`: no step that way, and no action to offer.
#[uniffi::export]
pub fn step_row(rows: Vec<u64>, moving: u64, up: bool) -> Option<u32> {
    sessions::step(&rows, &moving, up).map(|index| index as u32)
}

/// The extra key rows of daemon.jsonc's defaults (MB6): what a host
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
        fn hosts_changed(&self) {}
        fn sessions_changed(&self, _: String) {}
        fn screen_changed(&self, _: String, _: u64) {}
        fn settings_changed(&self, _: String) {}
        fn activity_changed(&self, _: u64, _: Vec<ActivityEntry>) {}
        fn toast(&self, _: ActivityEntry) {}
        fn attention(
            &self,
            _: String,
            _: u64,
            _: String,
            _: Option<String>,
            _: Option<AgentRow>,
            _: Option<NoticeRow>,
        ) {
        }
        fn attention_gone(&self, _: String, _: u64) {}
        fn dictation_done(&self, _: String, _: u64, _: String, _: bool) {}
        fn stop_asked(&self, _: String, _: u64, _: u32, _: String) {}
        fn picture_arrived(&self, _: u64, _: Vec<u8>, _: u32) {}
        fn picture_dropped(&self, _: u64) {}
        fn picture_view_changed(&self) {}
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
