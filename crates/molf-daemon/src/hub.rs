//! The one place that changes the sessions and tells every window it changed
//! (DM6, S3): starting and ending processes, what their ptys and agents say,
//! the GUI seat, and the daemon's own end.
//!
//! The pieces are elsewhere and mostly pure — the list and its clients in
//! `registry`, the seat in `seat`, where a session is in `cwd`, what its
//! agent does in `agent`. This file is where they meet the ptys, the clock
//! and the locks.
//!
//! Lock order is `registry` then an entry's `meta`, never the other way
//! round.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};

use molf_platform::{
    Dirs,
    persist::{self, Loaded, Writer},
};
use molf_proto::{
    CallError, CallResult, DaemonProblem, DaemonSettingsState, DeviceInfo, ErrorCode, InstalledAgent, Lifecycle,
    RefusedReason, RemoteStatus, SessionId, SessionInfo, SessionMeta, Spawn, Update, WirePath,
};
use molf_session::{Event, Session};

use crate::{
    clock::Clock,
    config::Config,
    cwd::ProcReading,
    entry::{Entry, Meta},
    launch::Launcher,
    names,
    registry::{Outbox, Persist, Registry, Removed},
    remote::{Remote, devices::now_secs, listen::AddressSource},
    seat::{Open, Pending},
    settings::SettingsFile,
    signal::Signal,
    state::DaemonState,
    tray::Tray,
};

/// A reported folder is believed once it has stayed put this long: a script
/// that `cd`s through five folders must not repaint the list five times (T14).
const CWD_SETTLE: Duration = Duration::from_millis(500);

/// How often the folder of a shell without integration is read from the
/// kernel (T14). Two equal readings are needed, so the list may lag a `cd` by
/// up to twice this — which is why integration is the default and this is the
/// fallback.
const PROC_POLL: Duration = Duration::from_secs(2);

/// Names of shells, for "a shell is in the foreground" (T14): only then does
/// the kernel's idea of the folder mean the person's `cd` and not a build
/// tool's.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "pwsh", "xonsh", "elvish"];

/// How long `Shutdown` waits for ptys to end after SIGHUP before leaving.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// How long leaving waits for connections to write what is queued for them.
const DRAIN_WAIT: Duration = Duration::from_secs(1);

pub struct Hub {
    pub dirs: Dirs,
    /// Names this start of the daemon (PR3).
    pub run: String,
    pub started: Instant,
    clock: Clock,
    launcher: Launcher,
    awake: crate::awake::Awake,
    registry: Mutex<Registry>,
    persist: Persist,
    config: RwLock<Config>,
    pump: Signal,
    compress: Signal,
    /// Whether a look at the foreground processes is already scheduled.
    proc_poll_armed: AtomicBool,
    /// Tells whoever owns the daemon that it is time to go.
    leaving: Sender<()>,
    tray: Arc<Tray>,
    /// The network side (MB5): listeners, devices, pairing.
    remote: Arc<Remote>,
    /// `daemon.json`, which the settings window reads and edits through
    /// the daemon (C13).
    settings: Arc<SettingsFile>,
    /// What became of each agent adapter, as last looked at (DM15).
    agents: Arc<Mutex<Vec<InstalledAgent>>>,
}

impl Hub {
    // Everything the daemon's parts are, handed over once, by `Daemon::assemble`
    // only: a struct for it would be this list again under another name.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        dirs: Dirs,
        config: Config,
        launcher: Launcher,
        tray: Arc<Tray>,
        leaving: Sender<()>,
        addresses: Box<dyn AddressSource>,
        settings: Arc<SettingsFile>,
        agents: Arc<Mutex<Vec<InstalledAgent>>>,
    ) -> Arc<Self> {
        let path = dirs.daemon_state_file();
        let clock = Clock::start();
        let mut restored = None;
        let hub = Arc::new_cyclic(|hub: &Weak<Hub>| {
            let report = {
                let (hub, clock) = (hub.clone(), clock.clone());
                // On the writer's thread, which the hub may be waiting for:
                // the problem is taken in on the clock's instead.
                move |error: Option<&str>| {
                    let (hub, error) = (hub.clone(), error.map(str::to_string));
                    clock.after(Duration::ZERO, move || {
                        if let Some(hub) = hub.upgrade() {
                            hub.write_failed(error);
                        }
                    });
                }
            };
            let (saved, writer, problem) = match persist::load::<DaemonState>(&path) {
                Loaded::Ok(document, clearance) => (Some(document), Some(Writer::reporting(clearance, report)), None),
                Loaded::Absent(clearance) => (None, Some(Writer::reporting(clearance, report)), None),
                Loaded::SetAside { kept_as, reason, clearance } => {
                    tracing::warn!("state file unusable ({reason}); kept as {}", kept_as.display());
                    let problem = DaemonProblem::StateSetAside { kept_as: kept_as.into(), detail: reason };
                    (None, Some(Writer::reporting(clearance, report)), Some(problem))
                }
                Loaded::Kept { reason } => {
                    tracing::warn!(
                        "state file {} unusable ({reason}); left in place, and nothing is saved",
                        path.display()
                    );
                    let problem = DaemonProblem::StateUnreadable { path: WirePath::new(&path), detail: reason };
                    (None, None, Some(problem))
                }
            };
            restored = saved;
            let remote = Arc::new(Remote::new(hub.clone(), &dirs, addresses));
            Self {
                remote,
                run: new_run_id(),
                started: Instant::now(),
                clock,
                launcher,
                awake: Default::default(),
                registry: Mutex::new(Registry::new(problem)),
                persist: Persist::new(writer),
                config: RwLock::new(config),
                pump: Signal::default(),
                compress: Signal::default(),
                proc_poll_armed: AtomicBool::new(false),
                leaving,
                tray,
                dirs,
                settings,
                agents,
            }
        });
        if let Some(bad) = std::env::var_os(crate::probation::ROLLED_BACK) {
            hub.registry.lock().unwrap().rolled_back = Some(DaemonProblem::RolledBack {
                path: WirePath::new(std::path::Path::new(&bad)),
                detail: format!(
                    "failed {} starts in a row; the last binary that ran for {} s serves instead",
                    crate::probation::TRIES,
                    crate::probation::PROVEN_AFTER.as_secs()
                ),
            });
        }
        if let Some(document) = restored {
            hub.restore(document);
        }
        hub
    }

    pub fn config(&self) -> Config {
        self.config.read().unwrap().clone()
    }

    pub fn set_config(&self, config: Config) {
        self.tray.want(config.tray);
        self.remote.configure(&config.remote);
        let remote_was = self.config().remote.enabled;
        let (extra_keys_changed, voice_changed) = {
            let mut current = self.config.write().unwrap();
            let changed = (current.extra_keys != config.extra_keys, current.voice.enabled != config.voice.enabled);
            *current = config;
            changed
        };
        // The rows are a property of this host, and the phone hears of a
        // change the moment daemon.json is reread (MB6); so does everyone
        // of the voice switch (V8).
        if extra_keys_changed {
            let extra_keys = self.config().extra_keys;
            self.registry.lock().unwrap().tell_devices(Update::MobileSettings { extra_keys });
        }
        if voice_changed {
            let enabled = self.config().voice.enabled;
            self.registry.lock().unwrap().broadcast(Update::Voice { enabled });
        }
        if remote_was != self.config().remote.enabled {
            self.keep_awake();
        }
    }

    pub fn remote(&self) -> &Arc<Remote> {
        &self.remote
    }

    // ------------------------------------------------------------ settings (C13)

    pub fn settings(&self) -> &Arc<SettingsFile> {
        &self.settings
    }

    /// Answers `reply_id` with `daemon.json`'s values, and from then on
    /// tells `client` every change. Under the store's lock: a change made
    /// in between is either in the answer or comes after it.
    pub fn subscribe_settings(&self, client: u64, reply_id: u32) {
        self.settings.with_state(|state| self.registry.lock().unwrap().subscribe_settings(client, reply_id, state));
    }

    pub fn settings_changed(&self, state: DaemonSettingsState) {
        self.registry.lock().unwrap().tell_settings(state);
    }

    /// The agent adapters as last looked at.
    pub fn agents(&self) -> Vec<InstalledAgent> {
        self.agents.lock().unwrap().clone()
    }

    /// Looks for the agents again — a CLI installed since the daemon
    /// started — and hands `then` what was found, from another thread.
    pub fn rescan_agents(&self, then: impl FnOnce(Vec<InstalledAgent>) + Send + 'static) {
        crate::adapters::install(&self.dirs, self.agents.clone(), then);
    }

    /// What the network side does now (MB5), for the settings window.
    pub fn remote_status(&self) -> RemoteStatus {
        let connected = self.registry.lock().unwrap().devices_connected();
        self.remote.status(connected)
    }

    /// The paired phones, each marked with whether it is connected now.
    pub fn devices(&self) -> Vec<DeviceInfo> {
        let registry = self.registry.lock().unwrap();
        let mut devices = self.remote.devices();
        for device in &mut devices {
            device.connected = molf_tls::Fingerprint::parse(&device.fingerprint)
                .is_some_and(|fingerprint| registry.device_connected(fingerprint));
        }
        devices
    }

    /// Runs `job` on the clock's thread after `delay`.
    pub fn after(&self, delay: Duration, job: impl FnOnce() + Send + 'static) {
        self.clock.after(delay, job);
    }

    /// The network side's problems changed: every subscriber hears the
    /// whole set again (D91).
    pub fn remote_problems_changed(&self) {
        let problems = self.remote.problems();
        let mut registry = self.registry.lock().unwrap();
        if registry.set_remote_problems(problems) {
            let problems = registry.problems();
            registry.broadcast(Update::Problems { problems });
        }
    }

    pub fn broadcast(&self, update: Update) {
        self.registry.lock().unwrap().broadcast(update);
    }

    pub fn send_to(&self, client: u64, update: Update) {
        self.registry.lock().unwrap().send_to(client, update);
    }

    pub fn close_remote_clients(&self, matches: impl Fn(molf_tls::Fingerprint) -> bool) {
        self.registry.lock().unwrap().close_remote_clients(matches);
    }

    pub fn set_remote(&self, client: u64, peer: crate::remote::Peer) {
        self.registry.lock().unwrap().set_remote(client, peer);
    }

    fn write_failed(&self, error: Option<String>) {
        if let Some(error) = &error {
            tracing::error!("state file not written: {error}");
        }
        let problem = error.map(|detail| DaemonProblem::StateNotWritten {
            path: WirePath::new(self.dirs.daemon_state_file()),
            detail,
        });
        let mut registry = self.registry.lock().unwrap();
        if registry.set_write_problem(problem) {
            let problems = registry.problems();
            registry.broadcast(Update::Problems { problems });
        }
    }

    // ------------------------------------------------------------ clients

    pub fn add_client(&self, outbox: Outbox, remote: Option<crate::remote::Peer>) -> Option<u64> {
        self.registry.lock().unwrap().add_client(outbox, remote)
    }

    pub fn remove_client(self: &Arc<Self>, client: u64) {
        let entries: Vec<Arc<Entry>> = {
            let mut registry = self.registry.lock().unwrap();
            registry.remove_client(client);
            registry.all().cloned().collect()
        };
        for entry in entries {
            entry.remove_watcher(client);
            // A permission request waiting for this window goes back to the
            // terminal.
            if entry.chat.lock().unwrap().remove_viewer(client) {
                entry.chat_wake.notify_all();
            }
        }
        self.consider_idle_exit();
    }

    // ------------------------------------------------------------ the chat view (D200)

    /// Sends every window that shows this session's chat what it has not
    /// seen of it.
    pub fn chat_publish(&self, entry: &Entry) {
        let _in_order = entry.chat_send.lock().unwrap();
        let updates = entry.chat.lock().unwrap().updates(entry.id);
        for (client, update) in updates {
            self.send_to(client, update);
        }
    }

    pub fn chat_attach(&self, client: u64, session: SessionId) -> Result<(), CallError> {
        let entry = self.find(session)?;
        entry.chat.lock().unwrap().add_viewer(client);
        self.chat_publish(&entry);
        Ok(())
    }

    pub fn chat_detach(&self, client: u64, session: SessionId) -> Result<(), CallError> {
        let entry = self.find(session)?;
        if entry.chat.lock().unwrap().remove_viewer(client) {
            entry.chat_wake.notify_all();
        }
        Ok(())
    }

    /// Something for the plugin to do. Refused while no run reports: there
    /// is nobody to take it.
    pub fn chat_order(&self, session: SessionId, order: crate::chat::Order) -> Result<(), CallError> {
        let entry = self.find(session)?;
        let mut chat = entry.chat.lock().unwrap();
        if chat.run().is_none() {
            return Err(CallError::new(ErrorCode::Failed));
        }
        chat.order(order);
        entry.chat_wake.notify_all();
        Ok(())
    }

    /// The agent waits for the chat: the list says so, as for any wait.
    pub fn chat_asked(&self, entry: &Entry, tool: &str) {
        if entry.meta.lock().unwrap().agent.asked(tool) {
            self.changed(entry);
        }
    }

    /// Answered from the chat: the agent works again, as after an answer
    /// typed into its terminal (S8).
    pub fn chat_answered(&self, entry: &Entry) {
        self.typed_into(entry);
    }

    pub fn chat_answer(&self, session: SessionId, ask: &str, allow: bool) -> Result<(), CallError> {
        let entry = self.find(session)?;
        if !entry.chat.lock().unwrap().answer(ask, allow) {
            // Answered already, in the terminal or by another window.
            return Err(CallError::new(ErrorCode::Stale));
        }
        entry.chat_wake.notify_all();
        Ok(())
    }

    /// The client said it only watches (TR3). It may have been the last thing
    /// keeping the daemon, so the idle check runs again.
    pub fn client_watches(self: &Arc<Self>, client: u64) {
        self.registry.lock().unwrap().set_watcher(client);
        self.consider_idle_exit();
    }

    /// Answers `reply_id` with the list, and from then on tells `client`
    /// what happens to it.
    pub fn subscribe(&self, client: u64, reply_id: u32) {
        let voice = self.config().voice.enabled;
        self.registry.lock().unwrap().subscribe(client, reply_id, voice);
    }

    pub fn snapshot(&self) -> Vec<SessionInfo> {
        self.registry.lock().unwrap().snapshot()
    }

    /// [`Hub::changed`], for the chat link: whether a session can be shown
    /// as a chat is part of what the list says of it.
    pub fn session_changed(&self, entry: &Entry) {
        self.changed(entry);
    }

    /// Tells every window about one session, and writes the metadata down if
    /// any of what is written changed.
    fn changed(&self, entry: &Entry) {
        let registry = self.registry.lock().unwrap();
        if registry.contains(entry.id) {
            registry.broadcast(Update::SessionChanged { session: entry.info() });
        }
        self.persist.save(registry);
    }

    // ------------------------------------------------------------ sessions

    pub fn find(&self, id: SessionId) -> Result<Arc<Entry>, CallError> {
        self.registry.lock().unwrap().get(id).ok_or_else(|| CallError::new(ErrorCode::NoSuchSession))
    }

    pub fn entries(&self) -> Vec<Arc<Entry>> {
        self.registry.lock().unwrap().listed().cloned().collect()
    }

    /// Brings back what the last daemon knew (D184): a session whose holder
    /// still answers goes on with its program and its screen; every other
    /// saved session gets a clean shell in its folder, without the output and
    /// the agent that were there (DM13, D62). A folder that is gone gets no
    /// shell anywhere else: the session waits as `MissingCwd`.
    fn restore(self: &Arc<Self>, document: DaemonState) {
        let mut held: std::collections::BTreeMap<u64, crate::launch::Holding> = std::collections::BTreeMap::new();
        for holding in self.launcher.holdings() {
            match held.get(&holding.id) {
                Some(kept) if kept.incarnation > holding.incarnation => end_holder(&holding.socket),
                Some(kept) => {
                    end_holder(&kept.socket);
                    held.insert(holding.id, holding);
                }
                None => {
                    held.insert(holding.id, holding);
                }
            }
        }
        let mut restored = Vec::new();
        {
            let mut registry = self.registry.lock().unwrap();
            registry.theme = document.theme;
            let saved = document.sessions.into_iter().map(|saved| (saved.id, Some(saved)));
            let orphans: Vec<(u64, Option<crate::state::SessionState>)> =
                held.keys().copied().map(|id| (id, None)).collect();
            for (id, saved) in saved.chain(orphans) {
                let id = SessionId(id);
                if id.0 == 0 || registry.contains(id) {
                    continue;
                }
                let holding = held.remove(&id.0);
                if saved.is_none() && holding.is_none() {
                    continue;
                }
                let cwd =
                    saved.as_ref().map(|saved| PathBuf::from(saved.cwd.clone())).unwrap_or_else(|| PathBuf::from("/"));
                let entry = Entry::new(
                    id,
                    Meta {
                        user_name: saved.as_ref().and_then(|saved| saved.user_name.clone()),
                        agent_name: saved.as_ref().and_then(|saved| saved.agent_name.clone()),
                        pinned: saved.as_ref().is_some_and(|saved| saved.pinned),
                        cwd: crate::cwd::CwdTrack::new(cwd),
                        cols: 80,
                        rows: 24,
                        history_lost: holding.is_none(),
                        resume: saved.as_ref().and_then(|saved| saved.resume.clone()).filter(|_| holding.is_none()),
                        colors: document.theme.colors,
                        palette: document.theme.palette,
                        accents: document.theme.accents,
                        ..Default::default()
                    },
                );
                registry.register(entry.clone());
                registry.list(id);
                restored.push((entry, holding));
            }
        }
        for (entry, holding) in restored {
            if let Some(holding) = holding
                && self.adopt_process(&entry, &holding).is_ok()
            {
                continue;
            }
            entry.meta.lock().unwrap().history_lost = true;
            let cwd = entry.meta.lock().unwrap().cwd.cwd().to_path_buf();
            if let Err(error) = self.start_process(&entry, cwd, None, Vec::new()) {
                tracing::error!(session = entry.id.0, "not restored: {error}");
            }
        }
        self.persist.save(self.registry.lock().unwrap());
    }

    fn adopt_process(self: &Arc<Self>, entry: &Arc<Entry>, holding: &crate::launch::Holding) -> std::io::Result<()> {
        let config = self.config();
        let (cwd, cols, rows, colors, palette) = {
            let mut meta = entry.meta.lock().unwrap();
            entry.adopt_incarnation(&mut meta, holding.incarnation);
            meta.lifecycle = Lifecycle::Running;
            (meta.cwd.cwd().to_path_buf(), meta.cols, meta.rows, meta.colors, meta.palette)
        };
        let palette = palette.map(|colors| colors.map(crate::convert::to_rgb));
        let launch = self.launcher.launch(
            &config,
            entry.id,
            holding.incarnation,
            cwd,
            None,
            Vec::new(),
            cols,
            rows,
            colors,
            palette,
        );
        let listener = self.listener_for(entry, holding.incarnation);
        match Session::adopt(molf_session::SessionId(entry.id.0), &holding.socket, &launch, listener) {
            Ok(session) => {
                {
                    let mut meta = entry.meta.lock().unwrap();
                    let size = session.size();
                    (meta.cols, meta.rows) = (size.cols, size.rows);
                    meta.history_lost = session.history_lost();
                    meta.cwd.restart(session.cwd());
                }
                tracing::info!(session = entry.id.0, incarnation = holding.incarnation, "adopted from its holder");
                entry.set_live(Arc::new(session), holding.incarnation);
                self.request_pump();
                self.arm_proc_poll();
                self.keep_awake();
                Ok(())
            }
            Err(error) => {
                tracing::warn!(session = entry.id.0, "its holder does not answer: {error}");
                let _ = std::fs::remove_file(&holding.socket);
                Err(error)
            }
        }
    }

    fn listener_for(self: &Arc<Self>, entry: &Arc<Entry>, incarnation: u32) -> molf_session::Listener {
        let (hub, weak_entry) = (Arc::downgrade(self), Arc::downgrade(entry));
        // Holds neither the hub nor the entry: a session that is gone must
        // not be kept by the reader of its dying pty.
        Arc::new(move |_, event| {
            let (Some(hub), Some(entry)) = (hub.upgrade(), weak_entry.upgrade()) else { return };
            // A reader thread of the process that was here before a restart
            // may still be finishing; nothing it says concerns the new one.
            if entry.incarnation() == incarnation {
                hub.on_session_event(&entry, incarnation, event);
            }
        })
    }

    pub fn spawn(self: &Arc<Self>, request: Spawn) -> Result<SessionInfo, CallError> {
        let cwd = existing_dir(request.cwd.as_path())?;
        let entry = {
            let mut registry = self.registry.lock().unwrap();
            if registry.shutting_down {
                return Err(CallError::refused(RefusedReason::ShuttingDown));
            }
            let entry = Entry::new(
                new_session_id(&registry),
                Meta {
                    user_name: request.name.filter(|n| !n.trim().is_empty()),
                    cwd: crate::cwd::CwdTrack::new(cwd.clone()),
                    cols: request.cols,
                    rows: request.rows,
                    colors: request.colors.or(registry.theme.colors),
                    palette: request.palette.or(registry.theme.palette),
                    accents: if request.accents.is_empty() { registry.theme.accents } else { request.accents },
                    ..Default::default()
                },
            );
            // Registered before the pty exists: a program that exits at once
            // still finds the record its exit belongs to (DM6). Nobody is told
            // about the session until it has actually started.
            registry.register(entry.clone());
            entry
        };

        match self.start_process(&entry, cwd, request.program, request.args) {
            Ok(()) => {
                let mut registry = self.registry.lock().unwrap();
                let info = entry.info();
                // The reader can finish before spawn lists the entry: an exit
                // already took the record out, and the row is not resurrected
                // (DM10).
                if registry.list(entry.id) {
                    registry.broadcast(Update::SessionAdded { session: info.clone() });
                }
                self.persist.save(registry);
                Ok(info)
            }
            Err(error) => {
                self.registry.lock().unwrap().remove(entry.id);
                Err(error)
            }
        }
    }

    /// A new pty and a new engine for this session: a new incarnation.
    fn start_process(
        self: &Arc<Self>,
        entry: &Arc<Entry>,
        cwd: PathBuf,
        program: Option<String>,
        args: Vec<String>,
    ) -> Result<(), CallError> {
        // Checked again right at the start, and never replaced by home or `/`
        // (DM9, DM13): a shell in another folder under the old name is worse
        // than no shell.
        if !cwd.is_dir() {
            entry.meta.lock().unwrap().lifecycle = Lifecycle::MissingCwd;
            return Err(CallError::new(ErrorCode::Missing).with_message(format!("{} is not a folder", cwd.display())));
        }
        let config = self.config();
        let (incarnation, cols, rows, colors, palette) = {
            let mut meta = entry.meta.lock().unwrap();
            let incarnation = entry.next_incarnation(&mut meta);
            meta.lifecycle = Lifecycle::Running;
            // The new shell may have no integration at all: its folder is
            // polled again until it speaks for itself (T14).
            meta.cwd.restart(cwd.clone());
            meta.agent.reset();
            meta.title.clear();
            (incarnation, meta.cols, meta.rows, meta.colors, meta.palette)
        };

        let palette = palette.map(|colors| colors.map(crate::convert::to_rgb));
        let launch =
            self.launcher.launch(&config, entry.id, incarnation, cwd, program, args, cols, rows, colors, palette);
        let listener = self.listener_for(entry, incarnation);
        match Session::spawn(molf_session::SessionId(entry.id.0), launch, listener) {
            Ok(session) => {
                entry.set_live(Arc::new(session), incarnation);
                self.request_pump();
                self.arm_proc_poll();
                self.keep_awake();
                Ok(())
            }
            Err(error) => {
                // The incarnation was counted for a process that never came:
                // a process of an earlier one must not stay as if it were it.
                entry.clear_live();
                entry.meta.lock().unwrap().lifecycle = Lifecycle::Failed { reason: error.to_string() };
                Err(CallError::failed(error.to_string()))
            }
        }
    }

    /// Retry, or Choose folder, for a session that has no process: its folder
    /// was gone when the daemon brought it back (DM13).
    pub fn restart(
        self: &Arc<Self>,
        id: SessionId,
        incarnation: u32,
        cwd: Option<WirePath>,
    ) -> Result<SessionInfo, CallError> {
        let entry = self.find(id)?;
        let current = entry.incarnation();
        if current != incarnation {
            return Err(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current));
        }
        if entry.has_process() {
            return Err(CallError::refused(RefusedReason::SessionRunning));
        }
        if self.registry.lock().unwrap().shutting_down {
            return Err(CallError::refused(RefusedReason::ShuttingDown));
        }
        let cwd = match cwd {
            Some(chosen) => existing_dir(chosen.as_path())?,
            None => entry.meta.lock().unwrap().cwd.cwd().to_path_buf(),
        };
        let result = self.start_process(&entry, cwd, None, Vec::new());
        self.changed(&entry);
        result.map(|()| entry.info())
    }

    /// `Kill` with `if_idle` (D115): refused while something other than a
    /// shell at its prompt is in the foreground, naming it.
    pub fn refuse_if_busy(&self, id: SessionId, incarnation: u32) -> Result<(), CallError> {
        let entry = self.find(id)?;
        let current = entry.incarnation();
        if current != incarnation {
            return Err(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current));
        }
        match self.running_program(&entry) {
            Some(program) => {
                let mut error = CallError::refused(RefusedReason::ProgramRunning);
                error.details.get_or_insert_default().program = Some(program.into());
                Err(error)
            }
            None => Ok(()),
        }
    }

    pub fn kill(self: &Arc<Self>, id: SessionId, incarnation: u32) -> Result<(), CallError> {
        let entry = self.find(id)?;
        let current = entry.incarnation();
        if current != incarnation {
            return Err(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current));
        }
        if let Some(session) = entry.live() {
            session.kill();
        }
        let mut registry = self.registry.lock().unwrap();
        // The process may have ended on its own in the meantime, and its
        // exit has then already removed the session and said so.
        if registry.remove(id) == Removed::Listed {
            registry.broadcast(Update::SessionRemoved { session: id });
            self.persist.save(registry);
        } else {
            drop(registry);
        }
        entry.wake_watchers();
        self.consider_idle_exit();
        Ok(())
    }

    pub fn rename(&self, id: SessionId, name: Option<String>) -> Result<(), CallError> {
        let entry = self.find(id)?;
        entry.meta.lock().unwrap().user_name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        self.changed(&entry);
        Ok(())
    }

    /// What closing the tab of this session would end besides a shell at
    /// its prompt (D115): the foreground group when it is not the session's
    /// own, or the session's own program when that is not a shell. A pty
    /// that no longer says who owns it has nothing left to lose.
    fn running_program(&self, entry: &Entry) -> Option<String> {
        let foreground = entry.live()?.foreground()?;
        let shell = SHELLS.contains(&foreground.comm.as_str())
            || self
                .config()
                .shell
                .as_deref()
                .is_some_and(|s| Path::new(s).file_name().is_some_and(|n| n == foreground.comm.as_str()));
        (!(foreground.leader && shell)).then(|| foreground.command())
    }

    /// The person moved a row of the list (S3), maybe across into the other
    /// section (D115). The order is written down and goes to every window
    /// whole; a row that changed sides goes as a change of the session first.
    pub fn reorder(&self, id: SessionId, index: u32, pinned: bool) -> Result<(), CallError> {
        let mut registry = self.registry.lock().unwrap();
        let (order, flipped) =
            registry.reorder(id, index, pinned).ok_or_else(|| CallError::new(ErrorCode::NoSuchSession))?;
        if let Some(entry) = flipped.then(|| registry.get(id)).flatten() {
            registry.broadcast(Update::SessionChanged { session: entry.info() });
        }
        registry.broadcast(Update::SessionsReordered { order });
        self.persist.save(registry);
        Ok(())
    }

    pub fn mark_seen(&self, id: SessionId) -> Result<(), CallError> {
        let entry = self.find(id)?;
        if entry.meta.lock().unwrap().agent.mark_seen() {
            self.changed(&entry);
        }
        Ok(())
    }

    /// The interactive client's geometry (DM8). Not written down: the next
    /// window to show the session sets its own.
    pub fn resize(&self, entry: &Entry, cols: u16, rows: u16) {
        if let Some(live) = entry.live() {
            live.resize(cols, rows);
        }
        {
            let mut meta = entry.meta.lock().unwrap();
            meta.cols = cols;
            meta.rows = rows;
        }
        entry.dirty.store(true, Ordering::Release);
        self.request_pump();
    }

    /// The theme of the window watching (T12). Kept so that a restart of the
    /// process starts in it; not written down.
    pub fn set_colors(
        &self,
        entry: &Entry,
        fg: u32,
        bg: u32,
        palette: Option<[u32; 16]>,
        accents: molf_proto::Accents,
    ) {
        {
            let mut meta = entry.meta.lock().unwrap();
            meta.colors = Some((fg, bg));
            if palette.is_some() {
                meta.palette = palette;
            }
            meta.accents = accents;
        }
        {
            let mut registry = self.registry.lock().unwrap();
            let theme =
                crate::state::Theme { colors: Some((fg, bg)), palette: palette.or(registry.theme.palette), accents };
            if registry.theme != theme {
                registry.theme = theme;
                self.persist.save(registry);
            }
        }
        if let Some(live) = entry.live() {
            live.set_colors(crate::convert::to_rgb(fg), crate::convert::to_rgb(bg));
            if let Some(colors) = palette {
                live.set_palette(colors.map(crate::convert::to_rgb));
            }
        }
        entry.dirty.store(true, Ordering::Release);
        self.request_pump();
    }

    // ------------------------------------------------------------ what the pty says

    fn on_session_event(self: &Arc<Self>, entry: &Arc<Entry>, incarnation: u32, event: Event) {
        let id = entry.id;
        match event {
            // The hot path: every chunk a program prints. No lock but the
            // pump's flag.
            Event::Output => {
                entry.dirty.store(true, Ordering::Release);
                entry.activity.store(true, Ordering::Release);
                self.request_pump();
                self.touch_history(entry);
                self.arm_proc_poll();
            }
            Event::Title(title) => {
                let names_from_agent = self.config.read().unwrap().names_from_agent;
                let renamed = {
                    let mut meta = entry.meta.lock().unwrap();
                    meta.title = title.clone();
                    name_from_agent(&mut meta, names_from_agent)
                };
                // The title itself is never a name (S4): it goes out as Meta,
                // and the list is not repainted for it. Only the name the
                // current agent put into it is (D106).
                self.registry.lock().unwrap().broadcast(Update::Meta(SessionMeta {
                    session: id,
                    incarnation,
                    title: Some(title),
                    ..Default::default()
                }));
                if renamed {
                    self.changed(entry);
                }
            }
            Event::Bell => {
                self.registry.lock().unwrap().broadcast(Update::Meta(SessionMeta {
                    session: id,
                    incarnation,
                    bell: true,
                    ..Default::default()
                }));
            }
            Event::Progress(progress) => {
                let progress = progress.map(wire_progress);
                let changed = std::mem::replace(&mut entry.meta.lock().unwrap().progress, progress) != progress;
                if changed {
                    self.changed(entry);
                }
            }
            Event::Pwd(Some(path)) => self.cwd_reported(entry, path),
            Event::Pwd(None) | Event::Notification { .. } => {}
            // The leading process ended on its own: the session goes, with
            // its output and its tab (DM10).
            Event::Exited(_) => {
                let mut registry = self.registry.lock().unwrap();
                // Shutdown's SIGHUP is not a natural exit: the record stays
                // so that the next daemon brings the session back (DM13).
                if registry.shutting_down {
                    return;
                }
                entry.meta.lock().unwrap().agent.exited();
                if registry.remove(id) == Removed::Listed {
                    registry.broadcast(Update::SessionRemoved { session: id });
                    self.persist.save(registry);
                } else {
                    drop(registry);
                }
                entry.wake_watchers();
                self.consider_idle_exit();
            }
        }
    }

    /// The shell said where it is (OSC 7). Believed after it has stayed put.
    fn cwd_reported(self: &Arc<Self>, entry: &Arc<Entry>, path: PathBuf) {
        let generation = entry.meta.lock().unwrap().cwd.reported(path);
        let (hub, entry) = (Arc::downgrade(self), Arc::downgrade(entry));
        self.clock.after(CWD_SETTLE, move || {
            let (Some(hub), Some(entry)) = (hub.upgrade(), entry.upgrade()) else { return };
            let settled = entry.meta.lock().unwrap().cwd.settled(generation);
            if let Some(path) = settled {
                hub.apply_cwd(&entry, path);
            }
        });
    }

    fn apply_cwd(&self, entry: &Entry, reported: PathBuf) {
        // Canonical once, on the way in (A11). A folder that cannot be
        // resolved is not a folder we were told about: the last good one stays.
        let Some(cwd) = canonical(&reported) else { return };
        // The folder is the name unless a prompt or a person gave another
        // (S4), so the list hears of every settled move.
        if entry.meta.lock().unwrap().cwd.set(cwd) {
            self.changed(entry);
        }
    }

    /// Schedules one look at the foreground processes.
    ///
    /// Driven by output, not by a timer of its own: a program that starts or
    /// a shell that changes folder prints something, and a daemon whose
    /// sessions are silent has nothing to look for and does not wake (A8).
    fn arm_proc_poll(self: &Arc<Self>) {
        if self.proc_poll_armed.swap(true, Ordering::AcqRel) {
            return;
        }
        let hub = Arc::downgrade(self);
        self.clock.after(PROC_POLL, move || {
            let Some(hub) = hub.upgrade() else { return };
            hub.proc_poll_armed.store(false, Ordering::Release);
            if hub.poll_proc() {
                hub.arm_proc_poll();
            }
        });
    }

    /// Returns whether another look is already known to be needed: a folder
    /// read once waits for its second, equal reading (T14).
    fn poll_proc(&self) -> bool {
        let configured_shell = self.config().shell;
        let mut again = false;
        for entry in self.entries() {
            let active = entry.activity.swap(false, Ordering::AcqRel);
            let waiting = entry.meta.lock().unwrap().cwd.awaits_proc();
            if !(active || waiting) || !entry.has_process() {
                continue;
            }
            if entry.meta.lock().unwrap().agent.reap(process_is_gone) {
                self.changed(&entry);
            }
            let Some(foreground) = entry.live().and_then(|s| s.foreground()) else { continue };
            // An adapter's CLI name is also its process name: the shim `exec`s it.
            if entry.meta.lock().unwrap().agent.presence(molf_agents::Agent::from_name(&foreground.comm), now_secs()) {
                self.changed(&entry);
            }
            let is_shell = SHELLS.contains(&foreground.comm.as_str())
                || configured_shell
                    .as_deref()
                    .is_some_and(|s| Path::new(s).file_name().is_some_and(|n| n == foreground.comm.as_str()));
            let reading = {
                let mut meta = entry.meta.lock().unwrap();
                // A shell that has reported its folder itself is not
                // second-guessed.
                if meta.cwd.believes_shell() {
                    continue;
                }
                meta.cwd.proc_read(foreground.cwd.filter(|_| is_shell))
            };
            match reading {
                ProcReading::Accepted(cwd) => self.apply_cwd(&entry, cwd),
                ProcReading::Again => again = true,
                ProcReading::Nothing => {}
            }
        }
        again
    }

    // ------------------------------------------------------------ agents (S7, S8)

    /// The person typed into the session: see `AgentTrack::typed`.
    pub fn typed_into(&self, entry: &Entry) {
        if entry.meta.lock().unwrap().agent.typed(now_secs()) {
            self.changed(entry);
        }
    }

    /// One hook of an agent adapter, already translated into our terms.
    pub fn agent_event(self: &Arc<Self>, event: molf_agents::HookEvent) {
        let Ok(entry) = self.find(SessionId(event.session)) else { return };
        let config = self.config();
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            // A hook of the process that was here before a restart must not
            // touch what is here now (S8).
            if entry.incarnation() != event.incarnation || !meta.lifecycle.is_running() {
                return;
            }
            let changed = meta.agent.apply(&event, config.names_from_prompt, now_secs());
            let resumed = matches!(event.signal, molf_agents::Signal::Started) && meta.resume.take().is_some();
            let mut renamed = changed.name.is_some() && changed.name != meta.agent_name;
            if renamed {
                meta.agent_name = changed.name.clone();
            }
            // A title set before the run was heard of — a resumed
            // conversation shows its name at once, before `SessionStart` is
            // delivered — is looked at again now that there is a run it can
            // belong to.
            renamed |= name_from_agent(&mut meta, config.names_from_agent);
            let unprogressed = matches!(event.signal, molf_agents::Signal::Ended) && meta.progress.take().is_some();
            (changed.shown || renamed || resumed || unprogressed, changed.watch, changed.conversation || resumed)
        };
        let (shown, watch, conversation) = changed;
        if conversation {
            self.persist.save(self.registry.lock().unwrap());
        }
        if let Some(pid) = watch {
            self.watch_agent(&entry, &event, pid);
        }
        if shown {
            self.changed(&entry);
        }
    }

    /// Notices an agent that dies without saying so: its process's end is
    /// handed in as the `Ended` it never sent.
    fn watch_agent(self: &Arc<Self>, entry: &Entry, event: &molf_agents::HookEvent, pid: u32) {
        let hub = Arc::downgrade(self);
        let ended = molf_agents::HookEvent { signal: molf_agents::Signal::Ended, ..event.clone() };
        match crate::process_watch::watch(pid, move || {
            if let Some(hub) = hub.upgrade() {
                hub.agent_event(ended);
            }
        }) {
            Ok(watch) => entry.meta.lock().unwrap().agent.adopt_watch(&event.run, watch),
            Err(error) => tracing::warn!("agent exit observation unavailable: {error}"),
        }
    }

    // ------------------------------------------------------------ the GUI seat (A4)

    pub fn register_gui(&self, client: u64) -> Result<(), CallError> {
        self.registry.lock().unwrap().register_gui(client)
    }

    /// Whether `client` looks without touching: somebody else holds the
    /// seat (DM8). A phone never does: it shows the session at its own size,
    /// and the size follows whoever typed last (MB3).
    pub fn is_observer(&self, client: u64) -> bool {
        let registry = self.registry.lock().unwrap();
        !registry.is_remote(client) && registry.gui().is_some_and(|gui| gui != client)
    }

    /// `None` means the answer comes later, when the GUI confirms.
    pub fn open_window(
        &self,
        requester: u64,
        reply_id: u32,
        request_id: String,
        cwd: Option<WirePath>,
    ) -> Option<CallResult> {
        let mut registry = self.registry.lock().unwrap();
        match registry.open_window(request_id.clone(), Pending { requester, reply_id }) {
            Open::Answer(result) => Some(*result),
            Open::Ask { gui } => {
                registry.send_to(gui, Update::OpenWindow { request_id, cwd });
                None
            }
        }
    }

    pub fn window_opened(&self, request_id: &str) {
        self.registry.lock().unwrap().window_opened(request_id);
    }

    // ------------------------------------------------------------ the pump

    pub fn request_pump(&self) {
        self.pump.raise();
    }

    /// Blocks until some session has something new to show, or until
    /// `due`, when a picture held back by its pace is.
    pub fn wait_for_pump(&self, due: Option<Instant>) {
        self.pump.wait(due);
    }

    /// The session printed: its history may have grown, worth compressing
    /// once it holds still (DM11). Cheap on the output path: one atomic, and
    /// the compressor is woken only if it did not already know.
    pub fn touch_history(&self, entry: &Entry) {
        if !entry.history_touched.swap(true, Ordering::AcqRel) {
            self.compress.raise();
        }
    }

    /// Pages of this session's history were read back: compress them again
    /// once it holds still, whatever the engine's token says.
    pub fn read_history(&self, entry: &Entry) {
        entry.history_read.store(true, Ordering::Release);
        self.compress.raise();
    }

    pub fn wait_for_compress(&self, due: Option<Instant>) {
        self.compress.wait(due);
    }

    // ------------------------------------------------------------ the end

    /// Leaves when there is nothing to keep alive: no living pty and no
    /// client (DM3). Naturally exited sessions are already gone (DM10).
    /// Not while the network is on (MB11): a phone may come at any time,
    /// and there is no window to bring the daemon back for it.
    pub fn keep_awake(&self) {
        let wanted =
            self.config().remote.enabled && self.registry.lock().unwrap().all().any(|entry| entry.has_process());
        self.awake.hold(wanted);
    }

    pub fn consider_idle_exit(self: &Arc<Self>) {
        self.keep_awake();
        let hub = Arc::downgrade(self);
        self.clock.after(self.config().idle_exit, move || {
            let Some(hub) = hub.upgrade() else { return };
            if hub.config().remote.enabled {
                return;
            }
            // Checked under the same lock a new client is counted under, so a
            // connection accepted a moment ago is never talking to a corpse.
            let mut registry = hub.registry.lock().unwrap();
            if registry.shutting_down || registry.has_clients() || registry.all().any(|e| e.has_process()) {
                return;
            }
            // Decided under the lock that counts clients and starts sessions:
            // a connection accepted after this is refused, not served by a
            // daemon on its way out.
            registry.shutting_down = true;
            hub.persist.save(registry);
            hub.leave();
        });
    }

    /// `Shutdown` (DM4): the sessions are written down as they are, ptys get
    /// SIGHUP, and the process ends once they are gone. The next daemon
    /// brings every one of them back as a clean shell (DM13).
    pub fn shutdown(self: &Arc<Self>) {
        let entries = {
            let mut registry = self.registry.lock().unwrap();
            if registry.shutting_down {
                return;
            }
            registry.shutting_down = true;
            // To everyone, subscribed or not: a client that sees this must
            // not start a new daemon (PR7).
            registry.tell_everyone(Update::ShuttingDown);
            let entries: Vec<Arc<Entry>> = registry.all().cloned().collect();
            self.persist.save(registry);
            entries
        };
        self.persist.flush();
        for entry in &entries {
            if let Some(session) = entry.live() {
                session.kill();
            }
        }
        let hub = self.clone();
        std::thread::spawn(move || {
            // A process that ignores SIGHUP must not keep the daemon — and the
            // lock, and the socket — for ever. Past the wait the daemon leaves;
            // it does not claim such a process ended (DM4, X3 in the archive).
            let deadline = Instant::now() + SHUTDOWN_WAIT;
            while Instant::now() < deadline && entries.iter().any(|e| e.live().is_some_and(|s| s.is_alive())) {
                std::thread::sleep(Duration::from_millis(20));
            }
            hub.leave();
        });
    }

    pub(crate) fn each_live(&self, act: impl Fn(&Session)) {
        let entries: Vec<Arc<Entry>> = self.registry.lock().unwrap().all().cloned().collect();
        for session in entries.iter().filter_map(|entry| entry.live()) {
            act(&session);
        }
    }

    /// Asks the owner of the daemon to end it (see `Daemon::close`).
    pub(crate) fn leave(&self) {
        let _ = self.leaving.send(());
    }

    /// Writes whatever is pending, now.
    pub fn flush(&self) {
        self.persist.flush();
    }

    /// Gives every connection the chance to write what is queued for it —
    /// above all `ShuttingDown`, without which a window takes the end for a
    /// crash and starts a new daemon (PR7). Bounded: a client that stopped
    /// reading must not keep the daemon.
    pub fn drain_outboxes(&self) {
        let deadline = Instant::now() + DRAIN_WAIT;
        while Instant::now() < deadline && self.registry.lock().unwrap().undelivered() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn new_run_id() -> String {
    format!("{:016x}", random_u64())
}

fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut file, &mut bytes);
    }
    let fallback =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
            ^ (std::process::id() as u64) << 32;
    match u64::from_le_bytes(bytes) {
        0 => fallback,
        value => value,
    }
}

/// Random and below 2^53: see `SessionId`.
fn new_session_id(registry: &Registry) -> SessionId {
    loop {
        let id = SessionId(random_u64() & ((1 << 53) - 1));
        if id.0 != 0 && !registry.contains(id) {
            return id;
        }
    }
}

fn canonical(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

/// The daemon's home, as a session's cwd would name it.
pub(crate) fn home() -> Option<PathBuf> {
    canonical(Path::new(&std::env::var_os("HOME")?))
}

/// `~` is the daemon's home: a phone cannot know it and asks for it by
/// name (spec/mobile.md, MB-4). Anything else is taken as written (DM11).
fn existing_dir(path: &Path) -> Result<PathBuf, CallError> {
    let home;
    let path = if path == Path::new("~") {
        home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("~"));
        home.as_path()
    } else {
        path
    };
    match canonical(path) {
        Some(dir) if dir.is_dir() => Ok(dir),
        _ => Err(CallError::new(ErrorCode::Missing).with_message(format!("{} is not a folder", path.display()))),
    }
}

// Signal zero checks existence without signalling the process. Never let an
// untrusted run token turn into kill(0) or a negative process-group target.
fn process_is_gone(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    if pid <= 0 {
        return false;
    }
    (unsafe { libc::kill(pid, 0) }) == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// The name the session's current agent put into the terminal title, taken
/// onto the ladder (S4, D106). Without a run that hooks announced, a title in
/// Claude Code's own form names the session all the same: a Claude started
/// past the shim still shows whose tab it is. Returns whether the name changed. Called for
/// every title, and Claude Code redraws its glyph about once a second while
/// it works: the same name again is no news.
fn name_from_agent(meta: &mut Meta, enabled: bool) -> bool {
    if !enabled {
        return false;
    }
    let running = meta.agent.running();
    let agent = running.unwrap_or(molf_agents::Agent::Claude);
    let Some(name) = agent.name_from_title(&meta.title).and_then(names::from_title) else { return false };
    if running.is_some() {
        meta.agent.titled();
    }
    if meta.agent_name.as_ref() == Some(&name) {
        return false;
    }
    meta.agent_name = Some(name);
    true
}

fn wire_progress(progress: molf_session::Progress) -> molf_proto::Progress {
    let state = match progress.state {
        molf_session::ProgressState::Normal => molf_proto::ProgressState::Normal,
        molf_session::ProgressState::Error => molf_proto::ProgressState::Error,
        molf_session::ProgressState::Indeterminate => molf_proto::ProgressState::Indeterminate,
        molf_session::ProgressState::Paused => molf_proto::ProgressState::Paused,
    };
    molf_proto::Progress { state, percent: progress.percent }
}

fn end_holder(socket: &std::path::Path) {
    match molf_hold::client::connect(socket) {
        Ok(held) => {
            let _ = held.control.hang_up();
            let _ = held.control.release();
        }
        Err(_) => {
            let _ = std::fs::remove_file(socket);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::process_is_gone;

    #[test]
    fn only_a_missing_positive_pid_proves_exit() {
        assert!(!process_is_gone(0));
        assert!(!process_is_gone(u32::MAX));
        assert!(!process_is_gone(std::process::id()));
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id();
        assert!(!process_is_gone(pid));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(process_is_gone(pid));
    }
}
