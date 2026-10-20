//! What Kotlin sees of the core (MB1): one `Core`, and two callback
//! interfaces — where the state is kept and who is told when something
//! changed. Here: the hosts, their lifetime with the app's, and managing
//! sessions. A showing's screen and keys are `terminal.rs`, dictation is
//! `dictation.rs`, the records they hand out `types.rs`.

use std::{collections::HashMap, net::SocketAddr, sync::Arc};

use molf_client::Client;
use molf_core::{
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
    accounts::{AccountProvider, HostAccounts},
    host::{HostLink, connect_first},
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
    /// A chat changed (D292): `chat()` has new rows, a message moved on, a
    /// question came or went.
    fn chat_changed(&self, host: String, session: u64);
    /// The host's extra key rows arrived or changed (MB6).
    fn settings_changed(&self, host: String);
    /// The host's Claude Code accounts changed (D341): `accounts()` has
    /// them as they are now — another usage, another choice, a move.
    fn accounts_changed(&self, host: String);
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
    /// there is nothing to. `daemon_on` names the host whose daemon the
    /// notice is about, by its name, only while there are several (D258):
    /// with one, "the daemon" says it all.
    fn dictation_done(
        &self,
        host: String,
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
        // A write to a socket the daemon closed raises SIGPIPE, whose default
        // ends the process. Rust ignores it only in a binary's `main`; an iOS
        // app is not one, and the JVM already ignores it on Android.
        #[cfg(target_vendor = "apple")]
        // SAFETY: setting a disposition to SIG_IGN touches no handler state
        // of ours; it is process-wide and idempotent.
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }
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
                    let waiting = all
                        .iter()
                        .filter(|s| lists.attention().ask(&Key::new(host.clone(), s.id.0)) == Some(Ask::Waiting))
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

    /// A host's sessions in the person's order (D210): pinned first; a row
    /// pinned elsewhere is at the line (D115, D233).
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

    /// A host's sessions as the window's list files them (S12, D290): a
    /// group per repository, by its name, then the ones in none. The phone
    /// has no projects of the person's — those live in the window's
    /// settings — so a repository is the only project it knows. Within a
    /// group the person's order, the checkout's own rows before each
    /// worktree's.
    pub fn groups(&self, host: String) -> Vec<SessionGroup> {
        let home = self.with_link_value(&host, HostLink::home).flatten();
        let lists = self.inner.lists.lock();
        let infos: Vec<&molf_proto::SessionInfo> =
            lists.sessions().arranged_of(&host).iter().filter_map(|key| lists.sessions().get(key)).collect();
        let rows = infos.iter().enumerate().map(|(index, s)| molf_core::projects::Row {
            key: index,
            host: (),
            cwd: s.cwd.as_path(),
            repo: s.repo.as_ref().map(|repo| (repo.root.as_path(), repo.worktree.as_path())),
        });
        molf_core::projects::groups(rows, &[])
            .into_iter()
            .map(|group| {
                let root = match &group.kind {
                    molf_core::projects::Kind::Repo((), root) => Some(root.clone()),
                    _ => None,
                };
                SessionGroup {
                    project: root.as_ref().and_then(|r| r.file_name()).map(|n| n.to_string_lossy().into_owned()),
                    folder: root.as_ref().map(|r| molf_proto::WirePath::new(r.clone()).display_from(home.as_deref())),
                    root: root.map(|r| r.to_string_lossy().into_owned()),
                    rows: group.rows.iter().map(|filed| SessionRow::new(infos[filed.key], home.as_deref())).collect(),
                }
            })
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
        let effects = self.inner.lists.lock().apply(lists::Event::Dropped(host.clone()));
        // Its notes go with it.
        self.inner.lists_did(effects);
        self.inner.listener.hosts_changed();
    }

    /// What home shows (D149): `wanted` while it stands, else the one
    /// kept, else the first host; "all" only while there are two or
    /// more. `None` only while nothing is paired. A read only — the
    /// interface asks it from inside its callbacks; it keeps what it shows
    /// with [`set_current`](Self::set_current).
    pub fn current(&self, wanted: Option<Current>) -> Option<Current> {
        let (kept, hosts) = {
            let stored = self.inner.stored.lock();
            (stored.current.clone(), stored.hosts.iter().map(|h| h.fingerprint.clone()).collect::<Vec<_>>())
        };
        Current::resolve(wanted, kept, &hosts)
    }

    /// Whether "All hosts" can be shown — the rule `current` keeps
    /// it by: two hosts or more.
    pub fn all_stands(&self) -> bool {
        let hosts: Vec<String> = self.inner.stored.lock().hosts.iter().map(|h| h.fingerprint.clone()).collect();
        Current::All.stands(&hosts)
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

    /// Where a new session can open (S5): the paired hosts whose link
    /// serves, in the order they were paired.
    pub fn spawn_targets(&self) -> Vec<String> {
        let hosts: Vec<String> = self.inner.stored.lock().hosts.iter().map(|h| h.fingerprint.clone()).collect();
        self.inner.lists.lock().sessions().spawn_targets(hosts)
    }

    /// The app went to the background (MB7, D126): every showing is
    /// detached now, and each link keeps its connection for the grace — a
    /// quick return needs no handshake — then lets it go, before Android
    /// kills the sockets underneath.
    pub fn background(&self) {
        self.inner.active.store(false, std::sync::atomic::Ordering::Release);
        let links = self.inner.links.lock();
        for link in links.values() {
            link.tell(link::phone::Event::Backgrounded);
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
            let links = self.inner.links.lock();
            for link in links.values() {
                link.tell(link::phone::Event::Foreground);
            }
        }
        // Hosts without a link yet.
        self.connect_all();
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
        self.spawn_in(host, "~".into(), cols, rows)
    }

    /// A new shell in `folder` on the host — a group's repository (S12),
    /// as `SessionGroup::root` names it, or `~` for the daemon's home.
    /// Blocks for the answer, as `spawn`.
    pub fn spawn_in(&self, host: String, folder: String, cols: u16, rows: u16) -> Result<u64, CoreError> {
        let spawn = molf_proto::Spawn {
            cwd: molf_proto::WirePath::new(std::path::PathBuf::from(folder)),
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
        self.inner.listener.notice(host, Notice::SpawnFailed);
        Err(failed)
    }

    /// A name of the person's; `None` puts the automatic one back (P10).
    pub fn rename(&self, host: String, session: u64, name: Option<String>) {
        self.inner.call(&host, Call::Rename { session: SessionId(session), name }, Notice::RenameRefused);
    }

    /// Waits for the daemon's durable queue ID; call on a background dispatcher.
    pub fn enqueue(&self, host: String, session: u64, text: String) -> Result<u64, CoreError> {
        let call = self
            .inner
            .lists
            .lock()
            .sessions()
            .enqueue(&Key::new(host.clone(), session), text)
            .ok_or(CoreError::Unreachable)?;
        let client = self.with_link_value(&host, HostLink::client).flatten().ok_or(CoreError::Unreachable)?;
        match client.call_blocking(call, crate::host::CONNECT_TIMEOUT) {
            CallResult::Enqueued { id } => Ok(id),
            _ => Err(CoreError::Failed),
        }
    }

    /// Waits for removal; a message already being delivered is refused.
    pub fn dequeue(&self, host: String, session: u64, id: u64) -> Result<(), CoreError> {
        let call = self
            .inner
            .lists
            .lock()
            .sessions()
            .dequeue(&Key::new(host.clone(), session), id)
            .ok_or(CoreError::Failed)?;
        let client = self.with_link_value(&host, HostLink::client).flatten().ok_or(CoreError::Unreachable)?;
        match client.call_blocking(call, crate::host::CONNECT_TIMEOUT) {
            CallResult::Ok => Ok(()),
            _ => Err(CoreError::Failed),
        }
    }

    /// Into the pinned section or out of it (D115): the row goes to the line
    /// between them — the end of the pinned, the start of the others — in
    /// the phone's order, and its daemon is told the flag. Not while the
    /// host is not connected (D244).
    pub fn set_pinned(&self, host: String, session: u64, pinned: bool) {
        let pin = sessions::Event::Pin(Key::new(host, session), pinned);
        let effects = self.inner.lists.lock().apply(lists::Event::Sessions(pin));
        self.inner.lists_did(effects);
    }

    /// The row dragged to `index` of its host's list — counted once it is
    /// taken out — into the section `pinned` names (S3, D115). The place is
    /// the phone's (D210); a pin is the session's, and its daemon is told.
    /// Across the line only while the host is connected (D244): otherwise
    /// the row goes back to where it was.
    pub fn reorder(&self, host: String, session: u64, index: u32, pinned: bool) {
        let place = sessions::Event::Place {
            key: Key::new(host.clone(), session),
            index: index as usize,
            pinned,
            among: Some(host),
        };
        let effects = self.inner.lists.lock().apply(lists::Event::Sessions(place));
        self.inner.lists_did(effects);
    }

    /// What Stop does to this session (S2): ask first when an agent ends
    /// with it, else end it. `None` when it is gone. A question: nothing
    /// is sent.
    pub fn stop_of(&self, host: String, session: u64) -> Option<Stop> {
        self.inner.lists.lock().sessions().stop(&Key::new(host, session)).map(Stop::from)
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
        let looked = attention::Event::Looked(Key::new(host, session));
        let effects = self.inner.lists.lock().apply(lists::Event::Attention(looked));
        self.inner.lists_did(effects);
    }

    // ---------------------------------------------------------------- accounts (D341)

    /// The host's accounts of `provider` — Claude Code's (D295, D340) or
    /// Codex's (D370) — as its daemon last said, with their usage now: how
    /// old an answer is depends on when this is asked. `None` while there is
    /// none to show — not said yet, a host without accounts of that
    /// provider, or a daemon that tells phones none.
    pub fn accounts(&self, host: String, provider: AccountProvider) -> Option<HostAccounts> {
        let accounts = self.with_link_value(&host, |link| link.accounts(provider.into())).flatten()?;
        let now =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default();
        let lists = self.inner.lists.lock();
        HostAccounts::new(&accounts, provider, now, |id| {
            lists.sessions().get(&Key::new(host.clone(), id)).map(|s| s.name.clone())
        })
    }

    /// New runs of `provider` on `host` start on the account `dir`
    /// (`AccountInfo::dir`): the daemon there writes the choice down and
    /// tells every window and phone. Claude Code's running sessions follow —
    /// idle ones at once, busy ones after their turn; Codex's keep theirs
    /// (`HostAccounts::moves_sessions`, D371). A refusal is told as a notice.
    pub fn set_account(&self, host: String, provider: AccountProvider, dir: String) {
        let dir = molf_proto::WirePath::new(std::path::PathBuf::from(dir));
        let call = Call::SetAccount { dir, provider: provider.into() };
        self.inner.call(&host, call, Notice::AccountRefused);
    }

    /// A folder on `host` gets its own account; `None` restores inheritance.
    pub fn set_project_account(
        &self,
        host: String,
        provider: AccountProvider,
        folder: String,
        account: Option<String>,
    ) {
        let call = Call::SetProjectAccount {
            provider: provider.into(),
            folder: std::path::PathBuf::from(folder).into(),
            account: account.map(|dir| std::path::PathBuf::from(dir).into()),
        };
        self.inner.call(&host, call, Notice::AccountRefused);
    }

    /// The usage of every account now rather than at the daemon's next
    /// look: the accounts were opened. The daemon asks at most every 30 s.
    pub fn refresh_usage(&self, host: String) {
        self.with_link(&host, |link| link.send(Call::RefreshUsage));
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

    /// Runs `f` on the host's link under `links`: `f` does not wait.
    pub(crate) fn with_link_value<T>(&self, host: &str, f: impl FnOnce(&HostLink) -> T) -> Option<T> {
        let fingerprint = Fingerprint::parse(host)?;
        let links = self.inner.links.lock();
        links.get(&fingerprint).map(f)
    }

    pub(crate) fn with_link(&self, host: &str, f: impl FnOnce(&HostLink)) {
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        let links = self.inner.links.lock();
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
        self.inner.lists.lock().sessions().incarnation(&Key::new(host, session))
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

    /// The link to `host` serves, or no longer does: pins and "seen" wait
    /// for it (D244).
    pub(crate) fn online(&self, host: &str, online: bool) {
        self.lists_take(lists::Event::Online(host.to_string(), online));
    }

    /// `host`'s daemon as `Subscribe` answered (D259).
    pub(crate) fn synced(&self, host: &str, state: DaemonState) {
        self.lists_take(lists::Event::Synced(host.to_string(), state));
    }

    /// An update of `host`'s list.
    pub(crate) fn updated(&self, host: &str, update: Update) {
        self.lists_take(lists::Event::Update(host.to_string(), update));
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
                sessions::Effect::SetPinned { key: Key { host, id }, pinned } => {
                    self.call(&host, Call::SetPinned { session: SessionId(id), pinned }, Notice::PinRefused)
                }
                sessions::Effect::Rows(host) | sessions::Effect::Refused(host) => {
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
                    let name = self.lists.lock().sessions().get(&key).map(|s| s.name.clone());
                    let Key { host, id: session } = key;
                    let dot = match ask {
                        Ask::Waiting => AgentDot::Waiting,
                        Ask::Done => AgentDot::Done,
                    };
                    self.listener.attention(host, session, name.unwrap_or_default(), dot);
                }
                attention::Effect::Retract(Key { host, id }) => self.listener.attention_gone(host, id),
                attention::Effect::MarkSeen(Key { host, id }) => {
                    self.send(&host, Call::MarkSeen { session: SessionId(id) })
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

    fn send(&self, host: &str, call: Call) {
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        let client = self.links.lock().get(&fingerprint).and_then(HostLink::client);
        if let Some(client) = client {
            client.send(call);
        }
    }

    /// A call whose refusal is `refused`, told; its success needs no
    /// answer.
    fn call(&self, host: &str, call: Call, refused: Notice) {
        let Some(fingerprint) = Fingerprint::parse(host) else { return };
        let client = self.links.lock().get(&fingerprint).and_then(HostLink::client);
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

/// Where one step up or down takes a row (S3): a screen reader's Move up
/// and Move down. `None`: no step that way, and no action to offer.
#[uniffi::export]
pub fn step_row(rows: Vec<ShownRow>, moving: u64, up: bool) -> Option<Slot> {
    let rows: Vec<(u64, bool)> = rows.iter().map(|r| (r.id, r.pinned)).collect();
    sessions::step(&rows, &moving, up).map(|(index, pinned)| Slot { index: index as u32, pinned })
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
        fn chat_changed(&self, _: String, _: u64) {}
        fn settings_changed(&self, _: String) {}
        fn accounts_changed(&self, _: String) {}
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
