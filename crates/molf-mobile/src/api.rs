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
    host::{HostLink, Msg, Reach, connect_first},
    store::{Storage, Stored, StoredHost},
    types::*,
};

/// The id of this computer's own daemon among the hosts (`connect_local`).
pub const LOCAL_HOST: &str = "local";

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
    fn chat_changed(&self, host: String, session: u64);
}

pub(crate) struct Inner {
    storage: Arc<dyn Storage>,
    pub(crate) listener: Arc<dyn Listener>,
    device_name: String,
    stored: Mutex<Stored>,
    /// Never held while `stored` is taken, nor while waiting for anything:
    /// a host's thread tells the interface, and the interface asks back.
    links: Mutex<HashMap<String, HostLink>>,
    /// Whether the app is in front: hosts are connected only then (MB7).
    active: Arc<std::sync::atomic::AtomicBool>,
    /// The recording under way: its target, and the PCM so far (MB12).
    pub(crate) dictation: Mutex<Option<crate::dictation::Dictation>>,
    pub(crate) discards: std::sync::atomic::AtomicU64,
    backgrounded: Mutex<Option<std::time::SystemTime>>,
    /// The directories of this computer's daemon, once `connect_local` named them.
    local_dirs: Mutex<Option<molf_platform::Dirs>>,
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
        // Rust ignores SIGPIPE only in binaries; in an app, a write to a socket the daemon closed kills the process.
        #[cfg(target_vendor = "apple")]
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }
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
                discards: std::sync::atomic::AtomicU64::new(0),
                backgrounded: Mutex::new(None),
                local_dirs: Mutex::new(None),
            }),
        })
    }

    /// The core's diagnostics: logcat on Android, stderr elsewhere.
    pub fn init_logging(&self) {
        init_logging();
    }

    pub fn log(&self, level: String, message: String) {
        match level.as_str() {
            "error" => tracing::error!(target: "molf::app", "{message}"),
            "warn" => tracing::warn!(target: "molf::app", "{message}"),
            _ => tracing::info!(target: "molf::app", "{message}"),
        }
    }

    /// The phone's own fingerprint, once it has an identity.
    pub fn fingerprint(&self) -> Option<String> {
        self.inner.stored.lock().unwrap().identity().map(|i| i.fingerprint.to_string())
    }

    /// This computer's daemon first, when there is a link to it, then the paired ones.
    pub fn hosts(&self) -> Vec<HostInfo> {
        let stored = self.inner.stored.lock().unwrap().hosts.clone();
        let links = self.inner.links.lock().unwrap();
        let local =
            links.contains_key(LOCAL_HOST).then(|| (LOCAL_HOST.to_string(), self.inner.device_name.clone(), vec![]));
        local
            .into_iter()
            .chain(stored.into_iter().map(|host| (host.fingerprint, host.name, host.addrs)))
            .map(|(id, name, addrs)| {
                let (state, sessions, waiting, needs_you) =
                    links.get(&id).map_or((HostState::Offline, 0, 0, 0), HostLink::summary);
                HostInfo {
                    id,
                    name,
                    addrs,
                    state,
                    sessions: sessions as u32,
                    waiting: waiting as u32,
                    needs_you: needs_you as u32,
                }
            })
            .collect()
    }

    pub fn sessions(&self, host: String) -> Vec<SessionRow> {
        self.with_link_value(&host, |link| {
            link.sessions(|all, home| all.iter().map(|s| SessionRow::new(s, home)).collect())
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
                    host.node = link.node.clone();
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
        let name = crate::host::client_name(&self.inner.device_name);
        let tunnel = link.node.as_deref().and_then(|node| molf_iroh::Tunnel::dial(node).ok());
        let addrs: Vec<SocketAddr> = link.addrs.iter().copied().chain(tunnel.as_ref().map(|t| t.1)).collect();
        let (framed, hello) = connect_first(&addrs, config, &name).map_err(|_| CoreError::Unreachable)?;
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
        drop(tunnel);
        {
            let mut stored = self.inner.stored.lock().unwrap();
            stored.hosts.push(StoredHost {
                fingerprint: id.clone(),
                name: if link.name.is_empty() { id[..8].to_string() } else { link.name.clone() },
                addrs: link.addrs.iter().map(ToString::to_string).collect(),
                node: link.node.clone(),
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
        let trip = std::time::SystemTime::now();
        *self.inner.backgrounded.lock().unwrap() = Some(trip);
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
                if *inner.backgrounded.lock().unwrap() != Some(trip)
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
        let away = self.inner.backgrounded.lock().unwrap().take().and_then(|since| since.elapsed().ok());
        let long = away.is_some_and(|away| away >= BACKGROUND_GRACE);
        {
            let links = self.inner.links.lock().unwrap();
            for link in links.values() {
                link.order(if long { Msg::Reconnect } else { Msg::Return });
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

    /// This computer's daemon, as the window reaches it (A1): the unix
    /// socket of the directories `dirs_args` name (`--config-dir DIR` and
    /// the rest; none for the defaults), and `daemon` — the `molf`
    /// executable — started there when nothing answers. The link takes the
    /// window's seat and is the host `LOCAL_HOST`; it is kept for the life
    /// of the core.
    pub fn connect_local(&self, dirs_args: Vec<String>, daemon: Option<String>, launchd: Option<String>) {
        self.inner.active.store(true, std::sync::atomic::Ordering::Release);
        let dirs = molf_platform::Dirs::resolve(&dirs_args);
        *self.inner.local_dirs.lock().unwrap() = Some(dirs.clone());
        let reach =
            Reach::Local { socket: dirs.socket(), daemon: daemon.map(|exe| (exe.into(), dirs.as_args())), launchd };
        let mut links = self.inner.links.lock().unwrap();
        if !links.contains_key(LOCAL_HOST) {
            links.insert(
                LOCAL_HOST.into(),
                HostLink::start(
                    LOCAL_HOST.into(),
                    reach,
                    self.inner.listener.clone(),
                    self.inner.device_name.clone(),
                    self.inner.active.clone(),
                ),
            );
        }
        drop(links);
        self.inner.listener.hosts_changed();
    }

    // ---------------------------------------------------------------- managing (MB-4)

    /// A new shell in the daemon's home, at this many cells (the phone's
    /// screen). Blocks for the answer; the session's id.
    pub fn spawn(&self, host: String, cols: u16, rows: u16) -> Result<u64, CoreError> {
        self.spawn_in(host, "~".into(), cols, rows, None)
    }

    /// A new shell in `folder` — `~` or absolute — in the window's colours.
    pub fn spawn_in(
        &self,
        host: String,
        folder: String,
        cols: u16,
        rows: u16,
        colors: Option<Colors>,
    ) -> Result<u64, CoreError> {
        let spawn = molf_proto::Spawn {
            cwd: molf_proto::WirePath::new(std::path::Path::new(&folder)),
            program: None,
            args: Vec::new(),
            cols,
            rows,
            name: None,
            colors: colors.as_ref().map(|c| (c.fg, c.bg)),
            palette: colors.as_ref().and_then(Colors::palette),
            accents: colors.as_ref().map(Colors::accents).unwrap_or_default(),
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

    /// Into the pinned section at its top, or out of it to the end (D115).
    pub fn set_pinned(&self, host: String, session: u64, pinned: bool) {
        let index = if pinned { 0 } else { u32::MAX };
        self.call(&host, Call::ReorderSession { session: SessionId(session), index, pinned });
    }

    /// The row dragged to `index` — its place in the whole list once it
    /// is taken out — and into the section `pinned` names (S3, D115). The
    /// daemon keeps pinned rows first whatever the index says, and its
    /// `SessionsReordered` is what the list follows.
    pub fn reorder(&self, host: String, session: u64, index: u32, pinned: bool) {
        self.call(&host, Call::ReorderSession { session: SessionId(session), index, pinned });
    }

    /// A clean shell for a session that has none (DM13): in its own folder
    /// again, or in `folder` when that one is gone for good.
    pub fn restart_session(&self, host: String, session: u64, folder: Option<String>) {
        let Some(incarnation) = self.with_link_value(&host, |link| link.incarnation(SessionId(session))).flatten()
        else {
            return;
        };
        let cwd = folder.map(|folder| molf_proto::WirePath::new(std::path::Path::new(&folder)));
        self.call(&host, Call::RestartSession { session: SessionId(session), incarnation, cwd });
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

    /// Closing the tab of an unpinned session (D115): only a shell at its
    /// prompt ends without a question. Blocks for the answer: `None` when
    /// the session ended, or the program that runs there, for the question.
    pub fn close_session(&self, host: String, session: u64) -> Option<String> {
        let id = SessionId(session);
        let (client, incarnation) = self.with_link_value(&host, |link| link.client().zip(link.incarnation(id)))??;
        match client.call_blocking(Call::Kill { session: id, incarnation, if_idle: true }, crate::host::CONNECT_TIMEOUT)
        {
            CallResult::Error(error) if error.reason() == Some(molf_proto::RefusedReason::ProgramRunning) => {
                Some(error.details.and_then(|d| d.program.map(String::from)).unwrap_or_default())
            }
            CallResult::Error(error) => {
                self.inner.listener.notice(host, code_name(&error));
                None
            }
            _ => None,
        }
    }

    /// The window's theme changed, or the session was made elsewhere (T12).
    pub fn set_colors(&self, host: String, session: u64, colors: Colors) {
        let call = Call::SetColors {
            session: SessionId(session),
            fg: colors.fg,
            bg: colors.bg,
            palette: colors.palette(),
            accents: colors.accents(),
        };
        self.call(&host, call);
    }

    /// The file's values over its defaults, as JSON (S2): what the owner
    /// reads, a key the file breaks replaced by its last valid value (S7).
    /// For this computer's files, from the default directories.
    pub fn settings(&self, file: SettingsFile) -> String {
        let (path, platform) = self.settings_path(file);
        let values = match file {
            SettingsFile::Window => {
                molf_settings::Store::<molf_settings::GuiSettings>::open(path, platform).snapshot().values.clone()
            }
            SettingsFile::Daemon => {
                molf_settings::Store::<molf_settings::DaemonSettings>::open(path, platform).snapshot().values.clone()
            }
        };
        values.to_string()
    }

    pub fn custom_theme(&self, text: String) -> Option<CustomTheme> {
        molf_settings::values::GhosttyTheme::parse(&text).ok().map(CustomTheme::from)
    }

    /// Sets one key, given as JSON, keeping the file's comments and order
    /// (S8). The words of a refusal, or `None` when it was written.
    pub fn set_setting(&self, file: SettingsFile, key: Vec<String>, value: String) -> Option<String> {
        let value: serde_json::Value = match serde_json::from_str(&value) {
            Ok(value) => value,
            Err(error) => return Some(error.to_string()),
        };
        let (path, platform) = self.settings_path(file);
        let key: Vec<&str> = key.iter().map(String::as_str).collect();
        let edit = [molf_settings::Edit::set(&key, value)];
        let result = match file {
            SettingsFile::Window => {
                let mut store = molf_settings::Store::<molf_settings::GuiSettings>::open(path, platform);
                let revision = store.snapshot().revision;
                store.apply(revision, &edit).map(drop).map_err(|e| format!("{e:?}"))
            }
            SettingsFile::Daemon => {
                let mut store = molf_settings::Store::<molf_settings::DaemonSettings>::open(path, platform);
                let revision = store.snapshot().revision;
                store.apply(revision, &edit).map(drop).map_err(|e| format!("{e:?}"))
            }
        };
        result.err()
    }

    /// A fresh pairing code for a phone (MB4); the one before it is dead.
    /// Blocks for the answer. `None` when the daemon refused, with the
    /// reason as a `notice` (`remote_disabled`, …).
    pub fn open_pairing(&self, host: String) -> Option<Pairing> {
        let client = self.with_link_value(&host, HostLink::client)??;
        match client.call_blocking(Call::OpenPairing, crate::host::CONNECT_TIMEOUT) {
            CallResult::PairingOpened { link, addrs, expires_in_secs, .. } => {
                Some(Pairing { link, addrs, expires_in_secs })
            }
            CallResult::Error(error) => {
                let reason = error.reason().and_then(|r| serde_json::to_value(r).ok()?.as_str().map(str::to_string));
                self.inner.listener.notice(host, reason.unwrap_or_else(|| code_name(&error)));
                None
            }
            _ => None,
        }
    }

    /// What is wrong with the daemon now, whole; empty when nothing is.
    pub fn problems(&self, host: String) -> Vec<DaemonIssue> {
        self.with_link_value(&host, HostLink::problems).unwrap_or_default()
    }

    /// Sessions `molf <folder>` asked this window to open (A4), each once.
    pub fn take_opened(&self, host: String) -> Vec<u64> {
        self.with_link_value(&host, HostLink::take_opened).unwrap_or_default()
    }

    /// Stops the daemon and every session in it (DM5): the window's Stop
    /// Daemon. The local link does not start it again (PR16).
    pub fn shutdown(&self, host: String) {
        self.with_link(&host, |link| link.send(Call::Shutdown));
    }

    pub fn shutdown_and_wait(&self, host: String) -> bool {
        let Some(client) = self.with_link_value(&host, HostLink::client).flatten() else { return false };
        matches!(client.call_blocking(Call::Shutdown, crate::host::CONNECT_TIMEOUT), CallResult::Ok)
    }

    /// The person looked at this session (P36).
    pub fn mark_seen(&self, host: String, session: u64) {
        self.with_link(&host, |link| link.send(Call::MarkSeen { session: SessionId(session) }));
    }

    pub fn chat_open(&self, host: String, session: u64) {
        self.with_link(&host, |link| link.chat_attach(SessionId(session)));
    }

    pub fn chat_close(&self, host: String, session: u64) {
        self.with_link(&host, |link| link.chat_detach(SessionId(session)));
    }

    pub fn chat(&self, host: String, session: u64) -> Option<ChatSnapshot> {
        self.with_link_value(&host, |link| link.chat(SessionId(session), |conversation| conversation.snapshot()))
            .flatten()
    }

    pub fn chat_commands(&self, host: String, session: u64) -> Vec<ChatCommandRow> {
        self.with_link_value(&host, |link| link.chat(SessionId(session), |conversation| conversation.commands()))
            .flatten()
            .unwrap_or_default()
    }

    pub fn chat_send(&self, host: String, session: u64, text: String) {
        self.mark_seen(host.clone(), session);
        self.call(&host, Call::ChatSend { session: SessionId(session), text });
    }

    pub fn chat_answer(&self, host: String, session: u64, ask: String, allow: bool) {
        self.call(&host, Call::ChatAnswer { session: SessionId(session), ask, allow });
    }

    pub fn chat_model(&self, host: String, session: u64, name: String) {
        self.chat_command(&host, session, molf_proto::ChatCommand::Model { name });
    }

    pub fn chat_effort(&self, host: String, session: u64, level: String) {
        self.chat_command(&host, session, molf_proto::ChatCommand::Effort { level });
    }

    pub fn chat_interrupt(&self, host: String, session: u64) {
        self.chat_command(&host, session, molf_proto::ChatCommand::Interrupt);
    }
}

impl Core {
    fn chat_command(&self, host: &str, session: u64, command: molf_proto::ChatCommand) {
        self.call(host, Call::ChatCommand { session: SessionId(session), command });
    }

    /// Runs `f` on the host's link under `links`: `f` does not wait.
    pub(crate) fn with_link_value<T>(&self, host: &str, f: impl FnOnce(&HostLink) -> T) -> Option<T> {
        self.inner.links.lock().unwrap().get(host).map(f)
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
        self.with_link_value(host, f);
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

    fn settings_path(&self, file: SettingsFile) -> (std::path::PathBuf, molf_platform::Platform) {
        let dirs = self.inner.local_dirs.lock().unwrap().clone().unwrap_or_else(|| molf_platform::Dirs::resolve(&[]));
        let path = match file {
            SettingsFile::Window => dirs.settings_file(),
            SettingsFile::Daemon => dirs.daemon_file(),
        };
        (path, molf_platform::Platform::current())
    }

    /// Lock order: `stored` before `links`, and neither is held while
    /// the other is taken the wrong way round — a host's thread tells the
    /// interface, and the interface asks `hosts()` back on that thread.
    fn connect_host(&self, fingerprint: Fingerprint) {
        if !self.inner.active.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let id = fingerprint.to_string();
        if self.inner.links.lock().unwrap().contains_key(&id) {
            return;
        }
        let (addrs, node): (Vec<SocketAddr>, Option<String>) = {
            let stored = self.inner.stored.lock().unwrap();
            let Some(host) = stored.hosts.iter().find(|h| h.fingerprint() == Some(fingerprint)) else { return };
            (host.addrs.iter().filter_map(|a| a.parse().ok()).collect(), host.node.clone())
        };
        let identity = self.identity();
        let mut links = self.inner.links.lock().unwrap();
        // Made meanwhile by another caller: that one stands.
        if links.contains_key(&id) {
            return;
        }
        links.insert(
            id.clone(),
            HostLink::start(
                id,
                Reach::Remote { fingerprint, addrs, node, identity },
                self.inner.listener.clone(),
                self.inner.device_name.clone(),
                self.inner.active.clone(),
            ),
        );
    }

    fn disconnect_host(&self, fingerprint: Fingerprint) {
        let link = self.inner.links.lock().unwrap().remove(&fingerprint.to_string());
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
    use tracing_subscriber::{filter::LevelFilter, layer::SubscriberExt as _};
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let journal = crate::journal::JournalLayer;
        #[cfg(target_os = "android")]
        let subscriber = tracing_subscriber::registry()
            .with(LevelFilter::INFO)
            .with(tracing_android::layer("molf").expect("logcat"))
            .with(journal);
        #[cfg(not(target_os = "android"))]
        let subscriber = tracing_subscriber::registry()
            .with(LevelFilter::INFO)
            .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
            .with(journal);
        let _ = tracing::subscriber::set_global_default(subscriber);
    });
}
