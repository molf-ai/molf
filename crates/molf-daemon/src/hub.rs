//! The map and the sessions on it (DM8, DM17): the one place that changes
//! them, and the one place that tells every window they changed.
//!
//! Lock order is `state` then an entry's `meta`, never the other way round.
//! Whatever is sent to subscribers is built while `state` is held, so a client
//! that subscribes gets a snapshot and then strictly what happened after it
//! (PR11) — never an older picture arriving on top of a newer one.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};

use molf_model::{
    persist::{Loaded, Versioned, Writer},
    project,
};
use molf_proto::{
    AgentInfo, AgentState, CallError, CallResult, Elsewhere, ErrorCode, Lifecycle, MapSnapshot, PathCheck, ProjectInfo,
    RefusedReason, Reply, ServerMessage, SessionId, SessionInfo, SessionMeta, Spawn, Update,
    WirePath,
};
use molf_proto::wake::Waker;
use molf_session::{Event, Session};
use molf_settings::paths::Dirs;

use crate::{
    clock::Clock,
    config::Config,
    entry::{CwdSource, Entry, Meta},
    launch::Launcher,
    state::{DaemonState, ProjectState, SavedLifecycle, SessionState},
};

/// A reported folder is believed once it has stayed put this long: a script
/// that `cd`s through five folders must not repaint the list five times (P32).
const CWD_SETTLE: Duration = Duration::from_millis(500);

/// How often the folder of a shell without integration is read from the
/// kernel (T18). Two equal readings are needed, so the list may lag a `cd` by
/// up to twice this — which is why integration is the default and this is the
/// fallback.
const PROC_POLL: Duration = Duration::from_secs(2);

/// Colours are dealt from a palette of this size, which the window owns.
const PROJECT_COLORS: u8 = 8;

/// Process names that mean "an agent is here" when no hook has said so yet.
const AGENT_PROCESSES: &[&str] = &["claude", "codex"];

/// Names of shells, for "a shell is in the foreground" (T18): only then does
/// the kernel's idea of the folder mean the person's `cd` and not a build
/// tool's.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "pwsh", "xonsh", "elvish"];

#[derive(Default)]
struct QueueCounts {
    pending: AtomicU64,
    high_water: AtomicU64,
}

#[derive(Clone)]
pub struct Outbox {
    sender: Sender<ServerMessage>,
    counts: Arc<QueueCounts>,
    waker: Arc<Waker>,
}

impl Outbox {
    pub fn new(sender: Sender<ServerMessage>, waker: Arc<Waker>) -> Self {
        Self { sender, waker, counts: Arc::new(QueueCounts::default()) }
    }

    pub fn send(&self, message: ServerMessage) {
        // Reserve before publishing: the consumer may finish before send returns.
        let pending = self.counts.pending.fetch_add(1, Ordering::AcqRel) + 1;
        if self.sender.send(message).is_ok() {
            self.counts.high_water.fetch_max(pending, Ordering::AcqRel);
            self.waker.wake();
        } else {
            self.counts.pending.fetch_sub(1, Ordering::AcqRel);
        }
    }

    pub fn delivered(&self) {
        self.counts.pending.fetch_sub(1, Ordering::AcqRel);
    }

    pub fn stats(&self) -> (u64, u64) {
        (self.counts.pending.load(Ordering::Acquire), self.counts.high_water.load(Ordering::Acquire))
    }

    pub fn reply(&self, id: u32, result: CallResult) {
        self.send(ServerMessage::Reply(Reply { id, result }));
    }

    pub fn error(&self, id: u32, error: CallError) {
        self.reply(id, CallResult::Error(error));
    }

    pub fn update(&self, update: Update) {
        self.send(ServerMessage::Update(update));
    }

    pub fn waker(&self) -> Arc<Waker> {
        self.waker.clone()
    }
}

struct Client {
    outbox: Outbox,
    /// Asked for the map and session lifecycle (`SubscribeSessions`).
    subscribed: bool,
}

#[derive(Debug, Clone)]
struct Project {
    root: PathBuf,
    name: Option<String>,
    color: u8,
}

impl Project {
    fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| folder_name(&self.root))
    }
}

/// A window asked for by `molf DIR` and not yet confirmed by the GUI (A4).
struct PendingWindow {
    requester: u64,
    reply_id: u32,
}

#[derive(Default)]
struct State {
    sessions: HashMap<SessionId, Arc<Entry>>,
    /// Creation order, which is the order the list shows (P4).
    order: Vec<SessionId>,
    projects: Vec<Project>,
    clients: HashMap<u64, Client>,
    gui: Option<u64>,
    pending_windows: HashMap<String, PendingWindow>,
    /// Requests the GUI has already honoured in this run: a repeat is
    /// answered, not opened twice.
    opened_windows: Vec<String>,
    next_ordinal: u32,
    next_client: u64,
    shutting_down: bool,
}

pub struct Hub {
    pub dirs: Dirs,
    /// Names this start of the daemon (PR3).
    pub run: String,
    pub started: Instant,
    pub clock: Clock,
    pub launcher: Launcher,
    state: Mutex<State>,
    config: RwLock<Config>,
    writer: Writer,
    /// What went wrong reading the state file, for `molf status` and the log.
    pub state_problem: Mutex<Option<String>>,
    pump_flag: Mutex<bool>,
    pump_signal: Condvar,
    pub stopping: AtomicBool,
    /// Whether a look at the foreground processes is already scheduled.
    proc_poll_armed: AtomicBool,
    /// Git, documents and observation. Set once, right after the hub exists:
    /// they publish through the hub's clients, so they cannot come first.
    pub services: std::sync::OnceLock<Arc<crate::services::Services>>,
    pub config_file: std::sync::OnceLock<Arc<crate::settings::DaemonConfigFile>>,
    /// How this process ends. A test replaces it; the product exits.
    exit: Mutex<Box<dyn Fn() + Send>>,
}

impl Hub {
    pub fn new(dirs: Dirs, config: Config, launcher: Launcher) -> Arc<Self> {
        let writer = Writer::start(dirs.daemon_state_file());
        let hub = Arc::new(Self {
            run: new_run_id(),
            started: Instant::now(),
            clock: Clock::start(),
            launcher,
            state: Mutex::new(State { next_ordinal: 1, next_client: 1, ..Default::default() }),
            config: RwLock::new(config),
            writer,
            state_problem: Mutex::new(None),
            pump_flag: Mutex::new(false),
            pump_signal: Condvar::new(),
            stopping: AtomicBool::new(false),
            proc_poll_armed: AtomicBool::new(false),
            services: std::sync::OnceLock::new(),
            config_file: std::sync::OnceLock::new(),
            exit: Mutex::new(Box::new(|| std::process::exit(0))),
            dirs,
        });
        hub.restore();
        hub
    }

    pub fn config(&self) -> Config {
        self.config.read().unwrap().clone()
    }

    pub fn set_config(&self, config: Config) {
        *self.config.write().unwrap() = config;
    }

    pub fn on_exit(&self, exit: impl Fn() + Send + 'static) {
        *self.exit.lock().unwrap() = Box::new(exit);
    }

    // ------------------------------------------------------------ clients

    pub fn add_client(&self, outbox: Outbox) -> u64 {
        let mut state = self.state.lock().unwrap();
        let id = state.next_client;
        state.next_client += 1;
        state.clients.insert(id, Client { outbox, subscribed: false });
        id
    }

    pub fn remove_client(self: &Arc<Self>, client: u64) {
        let mut state = self.state.lock().unwrap();
        state.clients.remove(&client);
        if state.gui == Some(client) {
            state.gui = None;
        }
        // Whoever asked this GUI for a window will not hear back: that is an
        // unknown outcome, and it is said rather than left hanging (A4).
        let orphaned: Vec<String> =
            state.pending_windows.iter().filter(|(_, p)| p.requester == client).map(|(k, _)| k.clone()).collect();
        for key in orphaned {
            state.pending_windows.remove(&key);
        }
        let entries: Vec<Arc<Entry>> = state.sessions.values().cloned().collect();
        drop(state);
        for entry in entries {
            entry.remove_watcher(client);
        }
        self.consider_idle_exit();
    }

    pub fn client_count(&self) -> usize {
        self.state.lock().unwrap().clients.len()
    }

    /// The snapshot and the switch to "send me what follows", as one step.
    pub fn subscribe(&self, client: u64) -> (Vec<SessionInfo>, MapSnapshot) {
        let mut state = self.state.lock().unwrap();
        if let Some(slot) = state.clients.get_mut(&client) {
            slot.subscribed = true;
        }
        (Self::sessions_of(&state), Self::map_of(&state))
    }

    pub fn snapshot(&self) -> (Vec<SessionInfo>, MapSnapshot) {
        let state = self.state.lock().unwrap();
        (Self::sessions_of(&state), Self::map_of(&state))
    }

    fn sessions_of(state: &State) -> Vec<SessionInfo> {
        state.order.iter().filter_map(|id| state.sessions.get(id)).map(|e| e.info()).collect()
    }

    fn map_of(state: &State) -> MapSnapshot {
        let mut projects: Vec<ProjectInfo> = state
            .projects
            .iter()
            .map(|p| ProjectInfo {
                root: WirePath::new(p.root.clone()),
                name: p.display_name(),
                color: p.color,
                missing: !p.root.is_dir(),
                branch: project::resolve(&p.root).git.and_then(|g| g.branch),
            })
            .collect();
        // By name, never by activity (P4). The daemon sorts so that every
        // window shows the same order without deciding anything itself (P29).
        projects.sort_by_key(|p| (p.name.to_lowercase(), p.root.clone()));
        MapSnapshot { projects }
    }

    fn broadcast(state: &State, update: Update) {
        for client in state.clients.values().filter(|c| c.subscribed) {
            client.outbox.update(update.clone());
        }
    }

    /// To every client: the daemon's settings are not part of the map, and a
    /// settings tab may be open in a window that never subscribed to sessions.
    pub fn broadcast_settings(&self, update: Update) {
        let state = self.state.lock().unwrap();
        for client in state.clients.values() {
            client.outbox.update(update.clone());
        }
    }

    fn send_to(state: &State, client: u64, update: Update) {
        if let Some(slot) = state.clients.get(&client) {
            slot.outbox.update(update);
        }
    }

    /// Tells every window about one session, and writes the metadata down.
    pub fn changed(&self, entry: &Entry) {
        let state = self.state.lock().unwrap();
        if state.sessions.contains_key(&entry.id) {
            Self::broadcast(&state, Update::SessionChanged { session: entry.info() });
        }
        self.save(&state);
    }

    fn map_changed(&self, state: &State) {
        Self::broadcast(state, Update::Map { map: Self::map_of(state) });
        self.save(state);
    }

    // ------------------------------------------------------------ persistence

    fn save(&self, state: &State) {
        let document = DaemonState {
            version: DaemonState::VERSION,
            projects: state
                .projects
                .iter()
                .map(|p| ProjectState { root: p.root.clone(), name: p.name.clone(), color: p.color })
                .collect(),
            sessions: state
                .order
                .iter()
                .filter_map(|id| state.sessions.get(id))
                .map(|entry| {
                    let meta = entry.meta.lock().unwrap();
                    SessionState {
                        id: entry.id.0,
                        cwd: meta.cwd.clone(),
                        launch_cwd: meta.launch_cwd.clone(),
                        home: meta.home.clone(),
                        user_name: meta.user_name.clone(),
                        prompt_name: meta.prompt_name.clone(),
                        default_name: meta.default_name.clone(),
                        cols: meta.cols,
                        rows: meta.rows,
                        lifecycle: match meta.lifecycle {
                            Lifecycle::Running => SavedLifecycle::Running,
                            Lifecycle::Exited { code } => SavedLifecycle::Exited { code },
                            Lifecycle::Stopped => SavedLifecycle::Stopped,
                            _ => SavedLifecycle::Interrupted,
                        },
                    }
                })
                .collect(),
        };
        self.writer.save(&document);
    }

    pub fn flush(&self) {
        self.writer.flush();
    }

    pub fn write_error(&self) -> Option<String> {
        self.writer.last_error()
    }

    /// Brings back what the last daemon knew (ST11): the projects, and every
    /// session as a record. A session that had a process gets a clean shell in
    /// its folder — without the output and without the agent that were there
    /// (D62). Stopped records wait for Restart; legacy Exited records are discarded (D68).
    fn restore(self: &Arc<Self>) {
        let document = match molf_model::persist::load::<DaemonState>(&self.dirs.daemon_state_file()) {
            Loaded::Ok(document) => document,
            Loaded::Absent => return,
            Loaded::Unusable { kept_as, reason } => {
                let problem = format!("state file unusable ({reason}); kept as {}", kept_as.display());
                eprintln!("{problem}");
                *self.state_problem.lock().unwrap() = Some(problem);
                return;
            }
        };
        let mut respawn = Vec::new();
        {
            let mut state = self.state.lock().unwrap();
            state.projects = document
                .projects
                .into_iter()
                .map(|p| Project { root: p.root, name: p.name, color: p.color })
                .collect();
            for saved in document.sessions {
                // Old state files may predate D68's removal on natural exit.
                if matches!(saved.lifecycle, SavedLifecycle::Exited { .. }) {
                    continue;
                }
                let id = SessionId(saved.id);
                if state.sessions.contains_key(&id) {
                    continue;
                }
                let had_process = saved.lifecycle == SavedLifecycle::Running;
                let lifecycle = match saved.lifecycle {
                    SavedLifecycle::Running | SavedLifecycle::Interrupted => Lifecycle::Interrupted,
                    SavedLifecycle::Exited { code } => Lifecycle::Exited { code },
                    SavedLifecycle::Stopped => Lifecycle::Stopped,
                };
                let ordinal = state.next_ordinal;
                state.next_ordinal += 1;
                let entry = Entry::new(
                    id,
                    ordinal,
                    Meta {
                        user_name: saved.user_name,
                        prompt_name: saved.prompt_name,
                        default_name: saved.default_name,
                        branch: project::resolve(&saved.cwd).git.and_then(|g| g.branch),
                        cwd: saved.cwd,
                        launch_cwd: saved.launch_cwd,
                        home: saved.home,
                        lifecycle,
                        cols: saved.cols,
                        rows: saved.rows,
                        // Said, not hidden: whatever was on this screen
                        // before is gone with the daemon that held it (ST4).
                        history_lost: true,
                        ..Default::default()
                    },
                );
                state.sessions.insert(id, entry.clone());
                state.order.push(id);
                if had_process {
                    respawn.push(entry);
                }
            }
        }
        for entry in respawn {
            let cwd = entry.meta.lock().unwrap().cwd.clone();
            if let Err(error) = self.start_process(&entry, cwd, None, Vec::new(), None) {
                eprintln!("session {} not restored: {error}", entry.id);
            }
        }
        let state = self.state.lock().unwrap();
        self.save(&state);
    }

    // ------------------------------------------------------------ sessions

    pub fn get(&self, id: SessionId) -> Option<Arc<Entry>> {
        self.state.lock().unwrap().sessions.get(&id).cloned()
    }

    pub fn find(&self, id: SessionId) -> Result<Arc<Entry>, CallError> {
        self.get(id).ok_or_else(|| CallError::new(ErrorCode::NoSuchSession))
    }

    pub fn entries(&self) -> Vec<Arc<Entry>> {
        let state = self.state.lock().unwrap();
        state.order.iter().filter_map(|id| state.sessions.get(id).cloned()).collect()
    }

    pub fn live_processes(&self) -> usize {
        self.entries().iter().filter(|e| e.has_process()).count()
    }

    pub fn spawn(self: &Arc<Self>, request: Spawn) -> Result<SessionInfo, CallError> {
        if self.stopping.load(Ordering::Acquire) {
            return Err(CallError::refused(RefusedReason::ShuttingDown));
        }
        let cwd = existing_dir(request.cwd.as_path())?;
        let home = match request.home {
            Some(home) => Some(canonical(home.as_path()).unwrap_or_else(|| home.0.clone())),
            None => None,
        };
        let colors = request.colors.as_deref().and_then(|c| match c {
            [fg, bg] => Some((*fg, *bg)),
            _ => None,
        });

        let entry = {
            let mut state = self.state.lock().unwrap();
            let id = new_session_id(&state.sessions);
            let ordinal = state.next_ordinal;
            state.next_ordinal += 1;
            let entry = Entry::new(
                id,
                ordinal,
                Meta {
                    user_name: request.name.filter(|n| !n.trim().is_empty()),
                    default_name: Some(folder_name(&cwd)),
                    cwd: cwd.clone(),
                    launch_cwd: cwd.clone(),
                    home,
                    cols: request.cols,
                    rows: request.rows,
                    colors,
                    palette: request.palette,
                    branch: project::resolve(&cwd).git.and_then(|g| g.branch),
                    ..Default::default()
                },
            );
            // Registered before the pty exists: a program that exits at once
            // still finds the record its exit belongs to (DM8). Nobody is told
            // about the session until it has actually started.
            state.sessions.insert(id, entry.clone());
            entry
        };

        match self.start_process(&entry, cwd, request.program, request.args, None) {
            Ok(()) => {
                let mut state = self.state.lock().unwrap();
                let info = entry.info();
                if matches!(info.lifecycle, Lifecycle::Exited { .. }) {
                    // The reader can finish before spawn publishes the entry.
                    // Return the launch outcome without resurrecting its row.
                    state.sessions.remove(&entry.id);
                } else {
                    state.order.push(entry.id);
                    Self::broadcast(&state, Update::SessionAdded { session: info.clone() });
                }
                self.save(&state);
                drop(state);
                self.arm_elsewhere(&entry);
                Ok(info)
            }
            Err(error) => {
                self.state.lock().unwrap().sessions.remove(&entry.id);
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
        prelude: Option<Vec<u8>>,
    ) -> Result<(), CallError> {
        // Checked again right at the start, and never replaced by home or `/`
        // (DM11, ST10): a shell in another folder under the old name is worse
        // than no shell.
        if !cwd.is_dir() {
            let mut meta = entry.meta.lock().unwrap();
            meta.lifecycle = Lifecycle::MissingCwd;
            return Err(CallError::new(ErrorCode::Missing).with_message(format!("{} is not a folder", cwd.display())));
        }
        let config = self.config();
        let (incarnation, cols, rows, colors, palette) = {
            let mut meta = entry.meta.lock().unwrap();
            meta.incarnation += 1;
            meta.lifecycle = Lifecycle::Running;
            meta.cwd = cwd.clone();
            // The new shell may have no integration at all: its folder is
            // polled again until it speaks for itself (T18).
            meta.cwd_source = CwdSource::Launch;
            meta.pending_cwd = None;
            meta.proc_candidate = None;
            meta.agent = None;
            meta.agent_run = None;
            meta.agent_watch = None;
            meta.closed_agent_runs.clear();
            meta.named_this_run = false;
            meta.mouse = false;
            meta.title.clear();
            (meta.incarnation, meta.cols, meta.rows, meta.colors, meta.palette.clone())
        };

        let palette = palette.as_deref().and_then(to_palette);
        let launch = self.launcher.launch(&config, entry.id, incarnation, cwd, program, args, cols, rows, colors, palette, prelude);
        let hub = Arc::downgrade(self);
        let id = entry.id;
        let listener: molf_session::Listener = Arc::new(move |_, event| {
            if let Some(hub) = hub.upgrade() {
                hub.on_session_event(id, incarnation, event);
            }
        });
        match Session::spawn(molf_session::SessionId(entry.id.0), launch, listener) {
            Ok(session) => {
                entry.set_live(Some(Arc::new(session)));
                self.request_pump();
                self.arm_proc_poll();
                Ok(())
            }
            Err(error) => {
                let mut meta = entry.meta.lock().unwrap();
                meta.lifecycle = Lifecycle::Failed { reason: error.to_string() };
                Err(CallError::failed(error.to_string()))
            }
        }
    }

    pub fn restart(
        self: &Arc<Self>,
        id: SessionId,
        expected_incarnation: u32,
        cwd: Option<WirePath>,
    ) -> Result<SessionInfo, CallError> {
        let entry = self.find(id)?;
        let (current, running, saved_cwd) = {
            let meta = entry.meta.lock().unwrap();
            (meta.incarnation, meta.lifecycle.is_running(), meta.cwd.clone())
        };
        if current != expected_incarnation {
            return Err(CallError::mismatch(ErrorCode::StaleIncarnation, expected_incarnation, current));
        }
        if running && entry.live().is_some_and(|s| s.is_alive()) {
            return Err(CallError::refused(RefusedReason::SessionRunning));
        }
        let cwd = match cwd {
            Some(chosen) => existing_dir(chosen.as_path())?,
            None => saved_cwd,
        };
        // What the last process left on screen goes above a rule in the new
        // engine as plain printed text. Modes, the alternate screen and a
        // half-finished escape sequence stay behind with the old engine (ST4).
        let prelude = entry.live().map(|old| old.restart_prelude());
        let result = self.start_process(&entry, cwd, None, Vec::new(), prelude);
        self.changed(&entry);
        result.map(|()| entry.info())
    }

    pub fn kill(self: &Arc<Self>, id: SessionId, expected_incarnation: Option<u32>) -> Result<(), CallError> {
        let entry = self.find(id)?;
        if let Some(expected) = expected_incarnation {
            let current = entry.incarnation();
            if current != expected {
                return Err(CallError::mismatch(ErrorCode::StaleIncarnation, expected, current));
            }
        }
        if let Some(session) = entry.live() {
            session.kill();
        }
        let mut state = self.state.lock().unwrap();
        state.sessions.remove(&id);
        state.order.retain(|other| *other != id);
        Self::broadcast(&state, Update::SessionRemoved { session: id });
        self.save(&state);
        drop(state);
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

    /// The only thing that moves a session's home (D57). Its folder and its
    /// process are untouched.
    pub fn move_session(self: &Arc<Self>, id: SessionId, home: Option<WirePath>) -> Result<(), CallError> {
        let entry = self.find(id)?;
        let home = home.map(|h| canonical(h.as_path()).unwrap_or(h.0));
        if let Some(root) = &home
            && !self.state.lock().unwrap().projects.iter().any(|p| &p.root == root)
        {
            return Err(CallError::new(ErrorCode::Missing).with_message("no such project"));
        }
        {
            let mut meta = entry.meta.lock().unwrap();
            meta.home = home;
            meta.elsewhere = None;
            meta.elsewhere_generation += 1;
        }
        self.changed(&entry);
        self.arm_elsewhere(&entry);
        Ok(())
    }

    pub fn mark_seen(&self, id: SessionId) -> Result<(), CallError> {
        let entry = self.find(id)?;
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            match meta.agent.as_mut() {
                Some(agent) if !agent.seen => {
                    agent.seen = true;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.changed(&entry);
        }
        Ok(())
    }

    // ------------------------------------------------------------ what the pty says

    fn on_session_event(self: &Arc<Self>, id: SessionId, incarnation: u32, event: Event) {
        let Some(entry) = self.get(id) else { return };
        // A reader thread of the process that was here before a restart may
        // still be finishing; nothing it says concerns the new one.
        if entry.incarnation() != incarnation {
            return;
        }
        match event {
            Event::Output => {
                entry.dirty.store(true, Ordering::Release);
                entry.activity.store(true, Ordering::Release);
                self.request_pump();
                self.arm_proc_poll();
            }
            Event::Title(title) => {
                entry.meta.lock().unwrap().title = title.clone();
                // The title never touches the map (P13): it goes out as Meta,
                // and the list is not repainted for it.
                let state = self.state.lock().unwrap();
                Self::broadcast(
                    &state,
                    Update::Meta(SessionMeta { session: id, incarnation, title: Some(title), ..Default::default() }),
                );
            }
            Event::Bell => {
                let state = self.state.lock().unwrap();
                Self::broadcast(
                    &state,
                    Update::Meta(SessionMeta { session: id, incarnation, bell: true, ..Default::default() }),
                );
            }
            Event::Modes { mouse } => {
                entry.meta.lock().unwrap().mouse = mouse;
                let state = self.state.lock().unwrap();
                Self::broadcast(
                    &state,
                    Update::Meta(SessionMeta { session: id, incarnation, mouse: Some(mouse), ..Default::default() }),
                );
            }
            Event::Pwd(Some(path)) => self.cwd_reported(&entry, path),
            Event::Pwd(None) | Event::Notification { .. } => {}
            Event::Exited(code) => {
                let mut state = self.state.lock().unwrap();
                // Shutdown deliberately persists Stopped metadata. Its SIGHUP
                // is not a natural shell exit and must not erase that record.
                if state.shutting_down || !state.sessions.contains_key(&id) {
                    return;
                }
                {
                    let mut meta = entry.meta.lock().unwrap();
                    meta.lifecycle = Lifecycle::Exited { code };
                    meta.agent = None;
                    meta.agent_run = None;
                    meta.agent_watch = None;
                    meta.mouse = false;
                }
                if state.order.contains(&id) {
                    state.sessions.remove(&id);
                    state.order.retain(|other| *other != id);
                    Self::broadcast(&state, Update::SessionExited { session: id, incarnation, code });
                    Self::broadcast(&state, Update::SessionRemoved { session: id });
                    self.save(&state);
                }
                drop(state);
                entry.wake_watchers();
                self.consider_idle_exit();
            }
        }
    }

    /// The shell said where it is (OSC 7). Believed after it has stayed put.
    fn cwd_reported(self: &Arc<Self>, entry: &Arc<Entry>, path: PathBuf) {
        let generation = {
            let mut meta = entry.meta.lock().unwrap();
            meta.cwd_source = CwdSource::Shell;
            meta.pending_cwd = Some(path);
            meta.cwd_generation += 1;
            meta.cwd_generation
        };
        let hub = Arc::downgrade(self);
        let entry = Arc::downgrade(entry);
        self.clock.after(CWD_SETTLE, move || {
            let (Some(hub), Some(entry)) = (hub.upgrade(), entry.upgrade()) else { return };
            let settled = {
                let mut meta = entry.meta.lock().unwrap();
                if meta.cwd_generation != generation { None } else { meta.pending_cwd.take() }
            };
            if let Some(path) = settled {
                hub.apply_cwd(&entry, path);
            }
        });
    }

    fn apply_cwd(self: &Arc<Self>, entry: &Arc<Entry>, reported: PathBuf) {
        // Canonical once, on the way in (A17). A folder that cannot be
        // resolved is not a folder we were told about: the last good one stays.
        let Some(cwd) = canonical(&reported) else { return };
        let branch = project::resolve(&cwd).git.and_then(|g| g.branch);
        {
            let mut meta = entry.meta.lock().unwrap();
            if meta.cwd == cwd && meta.branch == branch {
                return;
            }
            meta.cwd = cwd;
            meta.branch = branch;
        }
        self.changed(entry);
        self.arm_elsewhere(entry);
        // Source Control follows the active terminal's folder (G10).
        if let Some(services) = self.services.get() {
            services.session_moved(entry.id);
        }
    }

    /// Which registered project a folder stands in (DM18, D37): first by the
    /// repository — a linked worktree belongs to its repository's project —
    /// then by the deepest registered root that contains it.
    fn project_of(projects: &[Project], cwd: &Path) -> Option<Project> {
        let resolved = project::resolve(cwd);
        if resolved.git.is_some()
            && let Some(found) = projects.iter().find(|p| p.root == resolved.root)
        {
            return Some(found.clone());
        }
        projects
            .iter()
            .filter(|p| cwd.starts_with(&p.root))
            .max_by_key(|p| p.root.components().count())
            .cloned()
    }

    /// "↗ project · branch" lights up only after the session has stood in
    /// another registered project for the configured time (P7, P32).
    fn arm_elsewhere(self: &Arc<Self>, entry: &Arc<Entry>) {
        let (home, cwd) = {
            let meta = entry.meta.lock().unwrap();
            (meta.home.clone(), meta.cwd.clone())
        };
        let target = {
            let state = self.state.lock().unwrap();
            Self::project_of(&state.projects, &cwd)
        };
        let away = match (&home, &target) {
            (Some(home), Some(target)) if &target.root != home => Some(target.clone()),
            _ => None,
        };
        let (generation, cleared) = {
            let mut meta = entry.meta.lock().unwrap();
            meta.elsewhere_generation += 1;
            let cleared = away.is_none() && meta.elsewhere.take().is_some();
            (meta.elsewhere_generation, cleared)
        };
        if cleared {
            self.changed(entry);
        }
        let Some(target) = away else { return };
        let hub = Arc::downgrade(self);
        let weak = Arc::downgrade(entry);
        self.clock.after(self.config().elsewhere_after, move || {
            let (Some(hub), Some(entry)) = (hub.upgrade(), weak.upgrade()) else { return };
            {
                let mut meta = entry.meta.lock().unwrap();
                if meta.elsewhere_generation != generation {
                    return;
                }
                meta.elsewhere = Some(Elsewhere {
                    project: WirePath::new(target.root.clone()),
                    project_name: target.display_name(),
                    branch: meta.branch.clone(),
                });
            }
            hub.changed(&entry);
        });
    }

    fn rearm_all_elsewhere(self: &Arc<Self>) {
        for entry in self.entries() {
            self.arm_elsewhere(&entry);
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
    /// read once waits for its second, equal reading (T18).
    fn poll_proc(self: &Arc<Self>) -> bool {
        let configured_shell = self.config().shell;
        let mut again = false;
        for entry in self.entries() {
            let active = entry.activity.swap(false, Ordering::AcqRel);
            let waiting = entry.meta.lock().unwrap().proc_candidate.is_some();
            if !(active || waiting) || !entry.has_process() {
                continue;
            }
            self.reap_agent(&entry);
            let Some(foreground) = entry.live().and_then(|s| s.foreground()) else { continue };
            self.presence(&entry, &foreground.comm);
            // A shell that has reported its folder itself is not second-guessed.
            if entry.meta.lock().unwrap().cwd_source == CwdSource::Shell {
                continue;
            }
            let is_shell = SHELLS.contains(&foreground.comm.as_str())
                || configured_shell
                    .as_deref()
                    .is_some_and(|s| Path::new(s).file_name().is_some_and(|n| n == foreground.comm.as_str()));
            let Some(read) = foreground.cwd.filter(|_| is_shell) else {
                entry.meta.lock().unwrap().proc_candidate = None;
                continue;
            };
            let accepted = {
                let mut meta = entry.meta.lock().unwrap();
                if meta.proc_candidate.as_ref() == Some(&read) {
                    meta.proc_candidate = None;
                    meta.cwd_source = CwdSource::Proc;
                    true
                } else {
                    meta.proc_candidate = Some(read.clone());
                    again = true;
                    false
                }
            };
            if accepted {
                self.apply_cwd(&entry, read);
            }
        }
        again
    }

    // ------------------------------------------------------------ agents (DM15, P21)

    /// Output from the returning shell also detects a missing SessionEnd.
    /// A foreground tool is not evidence of exit: only ESRCH for the shim's
    /// own PID is. Permission errors and malformed run IDs retain the state.
    fn reap_agent(&self, entry: &Arc<Entry>) {
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            let gone = meta.agent_run.as_deref()
                .and_then(molf_agents::run_pid)
                .is_some_and(process_is_gone);
            if !gone { return; }
            meta.agent_watch = None;
            if let Some(run) = meta.agent_run.take() {
                meta.closed_agent_runs.insert(run);
            }
            meta.agent.take().is_some()
        };
        if changed { self.changed(entry); }
    }

    /// The foreground process can confirm that an agent is *there*. It can
    /// never say "waiting" or "done": without a hook the state is `unknown`,
    /// and that is what is shown (P35).
    fn presence(&self, entry: &Arc<Entry>, comm: &str) {
        let known = AGENT_PROCESSES.iter().find(|name| **name == comm);
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            match (known, meta.agent.as_ref()) {
                (Some(name), None) => {
                    meta.agent = Some(AgentInfo { name: name.to_string(), state: AgentState::Unknown, what: None, seen: true });
                    true
                }
                // Known only by its process, and the process is gone.
                (None, Some(_)) if meta.agent_run.is_none() => {
                    meta.agent = None;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.changed(entry);
        }
    }

    /// The person typed into the session. Neither CLI says anything between a
    /// permission being granted and the tool finishing, so an answer typed at
    /// a waiting agent is what ends "waiting" (DM15).
    pub fn typed_into(&self, entry: &Arc<Entry>) {
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            match meta.agent.as_mut() {
                Some(agent) if agent.state == AgentState::Waiting => {
                    agent.state = AgentState::Working;
                    agent.what = None;
                    agent.seen = true;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.changed(entry);
        }
    }

    /// One hook of an agent adapter, already translated into our terms.
    pub fn agent_event(self: &Arc<Self>, event: molf_agents::HookEvent) {
        use molf_agents::Signal;
        let Some(entry) = self.get(SessionId(event.session)) else { return };
        let names_from_prompt = self.config().names_from_prompt;
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            // A hook of the process that was here before a restart, or of an
            // agent run that has been replaced, must not touch what is here
            // now (DM15).
            if meta.incarnation != event.incarnation || !meta.lifecycle.is_running() {
                return;
            }
            if meta.closed_agent_runs.contains(&event.run) {
                return;
            }
            match (&meta.agent_run, &event.signal) {
                (_, Signal::Started) => {}
                (Some(run), _) if *run != event.run => return,
                _ => {}
            }
            let before_run = meta.agent_run.clone();
            let before = meta.agent.clone();
            let before_name = meta.prompt_name.clone();
            let mut agent = before.clone().filter(|a| a.name == event.agent).unwrap_or(AgentInfo {
                name: event.agent.clone(),
                state: AgentState::Present,
                what: None,
                seen: true,
            });
            match event.signal {
                Signal::Started => {
                    if let Some(previous) = meta.agent_run.replace(event.run.clone()) {
                        if previous != event.run { meta.closed_agent_runs.insert(previous); }
                    }
                    meta.named_this_run = false;
                    agent.state = AgentState::Present;
                    agent.what = None;
                    agent.seen = true;
                }
                Signal::Prompt { text } => {
                    meta.agent_run.get_or_insert(event.run.clone());
                    // The first prompt of a run names the session, once, and
                    // only the cleaned first words are kept (P11, DM16).
                    if names_from_prompt && !meta.named_this_run {
                        meta.named_this_run = true;
                        if let Some(name) = molf_model::names::from_prompt(&text) {
                            meta.prompt_name = Some(name);
                        }
                    }
                    agent.state = AgentState::Working;
                    agent.what = None;
                    agent.seen = true;
                }
                Signal::Working => {
                    meta.agent_run.get_or_insert(event.run.clone());
                    agent.state = AgentState::Working;
                    agent.what = None;
                    agent.seen = true;
                }
                Signal::Waiting { what } => {
                    meta.agent_run.get_or_insert(event.run.clone());
                    // The same request again is not a new request for
                    // attention (P33): `seen` survives a repeated hook.
                    if agent.state != AgentState::Waiting || agent.what.as_deref() != Some(what.as_str()) {
                        agent.seen = false;
                    }
                    agent.state = AgentState::Waiting;
                    agent.what = Some(what);
                }
                Signal::Done => {
                    meta.agent_run.get_or_insert(event.run.clone());
                    if agent.state != AgentState::Done {
                        agent.seen = false;
                    }
                    agent.state = AgentState::Done;
                    agent.what = None;
                }
                // No turn is running and none has just finished: it ends
                // "working", and leaves a finished turn finished until seen.
                Signal::Idle => {
                    meta.agent_run.get_or_insert(event.run.clone());
                    if matches!(agent.state, AgentState::Working | AgentState::Waiting) {
                        agent.state = AgentState::Present;
                        agent.what = None;
                        agent.seen = true;
                    }
                }
                Signal::Ended => {
                    meta.closed_agent_runs.insert(event.run.clone());
                    meta.agent_run = None;
                    meta.agent_watch = None;
                    meta.agent = None;
                    drop(meta);
                    if before.is_some() {
                        self.changed(&entry);
                    }
                    return;
                }
            }
            if meta.agent_run != before_run {
                meta.agent_watch = None;
                if let Some(pid) = meta.agent_run.as_deref().and_then(molf_agents::run_pid) {
                    let hub = Arc::downgrade(self);
                    let ended = molf_agents::HookEvent {
                        session: event.session, incarnation: event.incarnation,
                        agent: event.agent.clone(), run: event.run.clone(), signal: Signal::Ended,
                    };
                    match crate::process_watch::watch(pid, move || {
                        if let Some(hub) = hub.upgrade() { hub.agent_event(ended); }
                    }) {
                        Ok(watch) => meta.agent_watch = Some(watch),
                        Err(error) => eprintln!("agent exit observation unavailable: {error}"),
                    }
                }
            }
            meta.agent = Some(agent);
            return_changed(&before, &meta.agent, &before_name, &meta.prompt_name)
        };
        if changed {
            self.changed(&entry);
        }
    }

    // ------------------------------------------------------------ projects

    pub fn check_project_path(&self, typed: &str) -> PathCheck {
        let typed = typed.trim();
        if typed.is_empty() {
            return PathCheck::Empty;
        }
        let expanded = expand_home(typed);
        let Some(path) = canonical(&expanded).filter(|p| p.is_dir()) else {
            return PathCheck::NoFolder;
        };
        let state = self.state.lock().unwrap();
        let resolved = project::resolve(&path);
        // The repository's identity is looked at before "inside": a
        // repository of its own nested in a registered folder is another
        // object, not a subfolder of that project (P1, D58).
        if let Some(git) = &resolved.git {
            if let Some(existing) = state.projects.iter().find(|p| p.root == resolved.root) {
                return PathCheck::Exists { name: existing.display_name() };
            }
            return PathCheck::Git { root: WirePath::new(resolved.root.clone()), branch: git.branch.clone() };
        }
        if let Some(existing) = state.projects.iter().find(|p| p.root == path) {
            return PathCheck::Exists { name: existing.display_name() };
        }
        if let Some(outer) = state
            .projects
            .iter()
            .filter(|p| path.starts_with(&p.root))
            .max_by_key(|p| p.root.components().count())
        {
            return PathCheck::Inside { name: outer.display_name(), root: WirePath::new(outer.root.clone()) };
        }
        PathCheck::Folder { root: WirePath::new(path) }
    }

    pub fn create_project(self: &Arc<Self>, root: &WirePath) -> Result<(), CallError> {
        let root = match self.check_project_path(&root.display()) {
            PathCheck::Git { root, .. } | PathCheck::Folder { root } => root.0,
            PathCheck::Exists { .. } | PathCheck::Inside { .. } => {
                return Err(CallError::refused(RefusedReason::ProjectExists));
            }
            _ => return Err(CallError::new(ErrorCode::Missing)),
        };
        {
            let mut state = self.state.lock().unwrap();
            let color = (0..PROJECT_COLORS)
                .min_by_key(|c| state.projects.iter().filter(|p| p.color == *c).count())
                .unwrap_or(0);
            state.projects.push(Project { root, name: None, color });
            self.map_changed(&state);
        }
        self.rearm_all_elsewhere();
        Ok(())
    }

    /// The project leaves the list; its sessions stay open and become free
    /// ones (P2).
    pub fn remove_project(self: &Arc<Self>, root: &WirePath) -> Result<(), CallError> {
        let root = canonical(root.as_path()).unwrap_or_else(|| root.0.clone());
        let orphans: Vec<Arc<Entry>> = {
            let mut state = self.state.lock().unwrap();
            let before = state.projects.len();
            state.projects.retain(|p| p.root != root);
            if state.projects.len() == before {
                return Err(CallError::new(ErrorCode::Missing));
            }
            self.map_changed(&state);
            state.sessions.values().filter(|e| e.meta.lock().unwrap().home.as_ref() == Some(&root)).cloned().collect()
        };
        for entry in orphans {
            entry.meta.lock().unwrap().home = None;
            self.changed(&entry);
        }
        self.rearm_all_elsewhere();
        Ok(())
    }

    pub fn rename_project(&self, root: &WirePath, name: Option<String>) -> Result<(), CallError> {
        let root = canonical(root.as_path()).unwrap_or_else(|| root.0.clone());
        let mut state = self.state.lock().unwrap();
        let Some(found) = state.projects.iter_mut().find(|p| p.root == root) else {
            return Err(CallError::new(ErrorCode::Missing));
        };
        found.name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        self.map_changed(&state);
        Ok(())
    }

    // ------------------------------------------------------------ the GUI seat (A4)

    /// Atomic: of two GUI processes started at the same moment exactly one
    /// gets `Ok`, and the other hands its request to the winner and leaves.
    pub fn register_gui(&self, client: u64) -> Result<(), CallError> {
        let mut state = self.state.lock().unwrap();
        match state.gui {
            Some(holder) if holder != client && state.clients.contains_key(&holder) => {
                Err(CallError::refused(RefusedReason::GuiAlreadyRegistered))
            }
            _ => {
                state.gui = Some(client);
                Ok(())
            }
        }
    }

    pub fn is_gui(&self, client: u64) -> bool {
        self.state.lock().unwrap().gui == Some(client)
    }

    pub fn gui_registered(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.gui.is_some_and(|holder| state.clients.contains_key(&holder))
    }

    /// `None` means the answer comes later, when the GUI confirms.
    pub fn open_window(&self, requester: u64, reply_id: u32, request_id: String, cwd: Option<WirePath>) -> Option<CallResult> {
        let mut state = self.state.lock().unwrap();
        let Some(gui) = state.gui.filter(|holder| state.clients.contains_key(holder)) else {
            return Some(CallResult::Error(CallError::refused(RefusedReason::NoGui)));
        };
        if state.opened_windows.contains(&request_id) {
            return Some(CallResult::Ok);
        }
        if state.pending_windows.contains_key(&request_id) {
            // The same request again while the first is in flight: one window.
            return Some(CallResult::Error(CallError::refused(RefusedReason::Busy)));
        }
        state.pending_windows.insert(request_id.clone(), PendingWindow { requester, reply_id });
        Self::send_to(&state, gui, Update::OpenWindow { request_id, cwd });
        None
    }

    pub fn window_opened(&self, request_id: &str) {
        let mut state = self.state.lock().unwrap();
        state.opened_windows.push(request_id.to_string());
        if let Some(pending) = state.pending_windows.remove(request_id)
            && let Some(client) = state.clients.get(&pending.requester)
        {
            client.outbox.reply(pending.reply_id, CallResult::Ok);
        }
    }

    // ------------------------------------------------------------ the pump

    pub fn request_pump(&self) {
        *self.pump_flag.lock().unwrap() = true;
        self.pump_signal.notify_one();
    }

    /// Blocks until some session has something new to show.
    pub fn wait_for_pump(&self) {
        let mut flag = self.pump_flag.lock().unwrap();
        while !*flag {
            flag = self.pump_signal.wait(flag).unwrap();
        }
        *flag = false;
    }

    // ------------------------------------------------------------ the end

    /// Leaves when there is nothing to keep alive: no living pty, no client,
    /// no accepted work (DM4). Naturally exited sessions are already gone (D68).
    pub fn consider_idle_exit(self: &Arc<Self>) {
        let hub = Arc::downgrade(self);
        self.clock.after(self.config().idle_exit, move || {
            let Some(hub) = hub.upgrade() else { return };
            // Checked under the same lock a new client is counted under, so a
            // connection accepted a moment ago is never talking to a corpse.
            let state = hub.state.lock().unwrap();
            let idle = state.clients.is_empty()
                && !state.sessions.values().any(|e| e.has_process())
                && !hub.services.get().is_some_and(|s| s.has_work());
            if !idle {
                return;
            }
            hub.save(&state);
            drop(state);
            hub.leave();
        });
    }

    /// `Shutdown` (DM5): sessions are marked stopped and written down, ptys
    /// get SIGHUP, and the process ends once they are gone.
    pub fn shutdown(self: &Arc<Self>) {
        if self.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        let entries = self.entries();
        {
            let mut state = self.state.lock().unwrap();
            state.shutting_down = true;
            for entry in &entries {
                let mut meta = entry.meta.lock().unwrap();
                if meta.lifecycle.is_running() {
                    meta.lifecycle = Lifecycle::Stopped;
                }
            }
            // To everyone, subscribed or not: a client that sees this must
            // not start a new daemon (PR16).
            for client in state.clients.values() {
                client.outbox.update(Update::ShuttingDown);
            }
            self.save(&state);
        }
        self.flush();
        for entry in &entries {
            if let Some(session) = entry.live() {
                session.kill();
            }
        }
        let hub = self.clone();
        std::thread::spawn(move || {
            // A process that ignores SIGHUP must not keep the daemon — and the
            // lock, and the socket — for ever. Past the wait the daemon leaves;
            // it does not claim such a process ended (DM5).
            let deadline = Instant::now() + SHUTDOWN_WAIT;
            while Instant::now() < deadline && entries.iter().any(|e| e.live().is_some_and(|s| s.is_alive())) {
                std::thread::sleep(Duration::from_millis(20));
            }
            hub.leave();
        });
    }

    fn leave(&self) {
        self.flush();
        let _ = std::fs::remove_file(self.dirs.socket());
        eprintln!("molf daemon leaving");
        (self.exit.lock().unwrap())();
    }
}

fn return_changed(before: &Option<AgentInfo>, after: &Option<AgentInfo>, name_before: &Option<String>, name_after: &Option<String>) -> bool {
    before != after || name_before != name_after
}

/// How long `Shutdown` waits for ptys to end after SIGHUP before leaving.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

fn new_run_id() -> String {
    format!("{:016x}", random_u64())
}

fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut file, &mut bytes);
    }
    let fallback = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ (std::process::id() as u64) << 32;
    match u64::from_le_bytes(bytes) {
        0 => fallback,
        value => value,
    }
}

/// Random and below 2^53 (ST3): see `SessionId`.
fn new_session_id(taken: &HashMap<SessionId, Arc<Entry>>) -> SessionId {
    loop {
        let id = SessionId(random_u64() & ((1 << 53) - 1));
        if id.0 != 0 && !taken.contains_key(&id) {
            return id;
        }
    }
}

pub fn canonical(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

fn existing_dir(path: &Path) -> Result<PathBuf, CallError> {
    match canonical(path) {
        Some(dir) if dir.is_dir() => Ok(dir),
        _ => Err(CallError::new(ErrorCode::Missing).with_message(format!("{} is not a folder", path.display()))),
    }
}

fn expand_home(typed: &str) -> PathBuf {
    if let Some(rest) = typed.strip_prefix("~/").or_else(|| (typed == "~").then_some(""))
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(typed)
}

pub fn folder_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn to_palette(colors: &[u32]) -> Option<[molf_session::Rgb; 16]> {
    let colors: [u32; 16] = colors.try_into().ok()?;
    Some(colors.map(crate::pump::to_rgb))
}

// Signal zero checks existence without signalling the process. Never let an
// untrusted run token turn into kill(0) or a negative process-group target.
fn process_is_gone(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false; };
    if pid <= 0 { return false; }
    (unsafe { libc::kill(pid, 0) }) == -1
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[cfg(test)]
mod process_tests {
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

#[cfg(test)]
mod outbox_tests {
    use super::*;
    #[test]
    fn concurrent_producers_share_the_peak_and_delivery_drains_the_count() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let (waker, _reader) = molf_proto::wake::pair().unwrap();
        let outbox = Outbox::new(sender, Arc::new(waker));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let outbox = outbox.clone();
                scope.spawn(move || { for _ in 0..100 { outbox.update(Update::Unknown); } });
            }
        });
        assert_eq!(outbox.stats(), (400, 400));
        for remaining in (0..400).rev() {
            receiver.recv().unwrap();
            outbox.delivered();
            assert_eq!(outbox.stats(), (remaining, 400));
        }
        drop(receiver);
        outbox.update(Update::Unknown);
        assert_eq!(outbox.stats(), (0, 400));
    }
}
