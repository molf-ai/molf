//! The list of sessions (DM6, S3): the one place that changes it, and the one
//! place that tells every window it changed.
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

use molf_platform::persist::{self, Loaded, Versioned, Writer};
use molf_proto::{
    AgentInfo, AgentState, CallError, CallResult, ErrorCode, Lifecycle, RefusedReason, Reply, ServerMessage, SessionId,
    SessionInfo, SessionMeta, Spawn, Update, WirePath,
};
use molf_platform::wake::Waker;
use molf_session::{Event, Session};
use molf_platform::Dirs;

use crate::{
    clock::Clock,
    config::Config,
    entry::{CwdSource, Entry, Meta},
    launch::Launcher,
    names,
    state::{DaemonState, SessionState},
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
    /// Asked for the list and what happens to it (`SubscribeSessions`).
    subscribed: bool,
}

/// A window asked for by `molf DIR` and not yet confirmed by the GUI (A4).
struct PendingWindow {
    requester: u64,
    reply_id: u32,
}

#[derive(Default)]
struct State {
    sessions: HashMap<SessionId, Arc<Entry>>,
    /// The order the list shows: creation, then whatever the person moved
    /// (S3).
    order: Vec<SessionId>,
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
    /// `None` when the state file could be neither read nor set aside: it is
    /// left alone rather than replaced (ST8), and `state_problem` says why.
    writer: Option<Writer>,
    /// What went wrong reading the state file, for `molf status` and the log.
    pub state_problem: Option<String>,
    pump_flag: Mutex<bool>,
    pump_signal: Condvar,
    pub stopping: AtomicBool,
    /// Whether a look at the foreground processes is already scheduled.
    proc_poll_armed: AtomicBool,
    pub config_file: std::sync::OnceLock<Arc<crate::settings::DaemonConfigFile>>,
    /// The agent hooks' listener, kept so that leaving stops it and removes
    /// its socket (DM15).
    pub hooks: Mutex<Option<molf_agents::ListenerHandle>>,
    /// How this process ends. A test replaces it; the product exits.
    exit: Mutex<Box<dyn Fn() + Send>>,
}

impl Hub {
    pub fn new(dirs: Dirs, config: Config, launcher: Launcher) -> Arc<Self> {
        let path = dirs.daemon_state_file();
        let (saved, writer, problem) = match persist::load::<DaemonState>(&path) {
            Loaded::Ok(document, clearance) => (Some(document), Some(Writer::start(clearance)), None),
            Loaded::Absent(clearance) => (None, Some(Writer::start(clearance)), None),
            Loaded::SetAside { kept_as, reason, clearance } => {
                let problem = format!("state file unusable ({reason}); kept as {}", kept_as.display());
                (None, Some(Writer::start(clearance)), Some(problem))
            }
            Loaded::Kept { reason } => {
                let problem = format!("state file {} unusable ({reason}); left in place, and nothing is saved", path.display());
                (None, None, Some(problem))
            }
        };
        if let Some(problem) = &problem {
            eprintln!("{problem}");
        }
        let hub = Arc::new(Self {
            run: new_run_id(),
            started: Instant::now(),
            clock: Clock::start(),
            launcher,
            state: Mutex::new(State { next_ordinal: 1, next_client: 1, ..Default::default() }),
            config: RwLock::new(config),
            writer,
            state_problem: problem,
            pump_flag: Mutex::new(false),
            pump_signal: Condvar::new(),
            stopping: AtomicBool::new(false),
            proc_poll_armed: AtomicBool::new(false),
            config_file: std::sync::OnceLock::new(),
            hooks: Mutex::new(None),
            exit: Mutex::new(Box::new(|| std::process::exit(0))),
            dirs,
        });
        if let Some(document) = saved {
            hub.restore(document);
        }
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
            // Whoever asked this GUI for a window will not hear back from it:
            // whether the window came up is unknown, and that is said rather
            // than left hanging (A4).
            for (_, pending) in std::mem::take(&mut state.pending_windows) {
                Self::reply_to(&state, pending.requester, pending.reply_id, CallResult::Error(CallError::new(ErrorCode::Unknown)));
            }
        }
        // A requester that left needs no answer.
        state.pending_windows.retain(|_, pending| pending.requester != client);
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
    pub fn subscribe(&self, client: u64) -> Vec<SessionInfo> {
        let mut state = self.state.lock().unwrap();
        if let Some(slot) = state.clients.get_mut(&client) {
            slot.subscribed = true;
        }
        Self::sessions_of(&state)
    }

    pub fn snapshot(&self) -> Vec<SessionInfo> {
        Self::sessions_of(&self.state.lock().unwrap())
    }

    fn sessions_of(state: &State) -> Vec<SessionInfo> {
        state.order.iter().filter_map(|id| state.sessions.get(id)).map(|e| e.info()).collect()
    }

    fn broadcast(state: &State, update: Update) {
        for client in state.clients.values().filter(|c| c.subscribed) {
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

    // ------------------------------------------------------------ persistence

    fn save(&self, state: &State) {
        let document = DaemonState {
            version: DaemonState::VERSION,
            sessions: state
                .order
                .iter()
                .filter_map(|id| state.sessions.get(id))
                .map(|entry| {
                    let meta = entry.meta.lock().unwrap();
                    SessionState {
                        id: entry.id.0,
                        cwd: WirePath::new(meta.cwd.clone()),
                        user_name: meta.user_name.clone(),
                        prompt_name: meta.prompt_name.clone(),
                        cols: meta.cols,
                        rows: meta.rows,
                    }
                })
                .collect(),
        };
        if let Some(writer) = &self.writer {
            writer.save(&document);
        }
    }

    pub fn flush(&self) {
        if let Some(writer) = &self.writer {
            writer.flush();
        }
    }

    pub fn write_error(&self) -> Option<String> {
        self.writer.as_ref().and_then(Writer::last_error)
    }

    /// Brings back what the last daemon knew, one rule for a crash and for an
    /// explicit stop (DM13): every saved session, with its id, folder and
    /// names, gets a clean shell in that folder — without the output and
    /// without the agent that were there (D62). A folder that is gone gets no
    /// shell anywhere else: the session waits as `MissingCwd`.
    fn restore(self: &Arc<Self>, document: DaemonState) {
        let mut respawn = Vec::new();
        {
            let mut state = self.state.lock().unwrap();
            for saved in document.sessions {
                let id = SessionId(saved.id);
                if id.0 == 0 || state.sessions.contains_key(&id) {
                    continue;
                }
                let ordinal = state.next_ordinal;
                state.next_ordinal += 1;
                let entry = Entry::new(
                    id,
                    ordinal,
                    Meta {
                        user_name: saved.user_name,
                        prompt_name: saved.prompt_name,
                        cwd: saved.cwd.into(),
                        cols: saved.cols,
                        rows: saved.rows,
                        // Said, not hidden: whatever was on this screen
                        // before is gone with the daemon that held it.
                        history_lost: true,
                        ..Default::default()
                    },
                );
                state.sessions.insert(id, entry.clone());
                state.order.push(id);
                respawn.push(entry);
            }
        }
        for entry in respawn {
            let cwd = entry.meta.lock().unwrap().cwd.clone();
            if let Err(error) = self.start_process(&entry, cwd, None, Vec::new()) {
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
        let colors = request.colors;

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
                    cwd: cwd.clone(),
                    cols: request.cols,
                    rows: request.rows,
                    colors,
                    palette: request.palette,
                    ..Default::default()
                },
            );
            // Registered before the pty exists: a program that exits at once
            // still finds the record its exit belongs to (DM6). Nobody is told
            // about the session until it has actually started.
            state.sessions.insert(id, entry.clone());
            entry
        };

        match self.start_process(&entry, cwd, request.program, request.args) {
            Ok(()) => {
                let mut state = self.state.lock().unwrap();
                let info = entry.info();
                // The reader can finish before spawn publishes the entry: an
                // exit already took the record out, and the row is not
                // resurrected (DM10).
                if state.sessions.contains_key(&entry.id) {
                    state.order.push(entry.id);
                    Self::broadcast(&state, Update::SessionAdded { session: info.clone() });
                }
                self.save(&state);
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
    ) -> Result<(), CallError> {
        // Checked again right at the start, and never replaced by home or `/`
        // (DM9, DM13): a shell in another folder under the old name is worse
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
            // polled again until it speaks for itself (T14).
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
            (meta.incarnation, meta.cols, meta.rows, meta.colors, meta.palette)
        };

        let palette = palette.map(|colors| colors.map(crate::convert::to_rgb));
        let launch = self.launcher.launch(&config, entry.id, incarnation, cwd, program, args, cols, rows, colors, palette);
        let hub = Arc::downgrade(self);
        let id = entry.id;
        let listener: molf_session::Listener = Arc::new(move |_, event| {
            if let Some(hub) = hub.upgrade() {
                hub.on_session_event(id, incarnation, event);
            }
        });
        match Session::spawn(molf_session::SessionId(entry.id.0), launch, listener) {
            Ok(session) => {
                entry.set_live(Arc::new(session), incarnation);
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

    /// Retry, or Choose folder, for a session that has no process: its folder
    /// was gone when the daemon brought it back (DM13).
    pub fn restart(
        self: &Arc<Self>,
        id: SessionId,
        expected_incarnation: u32,
        cwd: Option<WirePath>,
    ) -> Result<SessionInfo, CallError> {
        let entry = self.find(id)?;
        let (current, saved_cwd) = {
            let meta = entry.meta.lock().unwrap();
            (meta.incarnation, meta.cwd.clone())
        };
        if current != expected_incarnation {
            return Err(CallError::mismatch(ErrorCode::StaleIncarnation, expected_incarnation, current));
        }
        if entry.has_process() {
            return Err(CallError::refused(RefusedReason::SessionRunning));
        }
        let cwd = match cwd {
            Some(chosen) => existing_dir(chosen.as_path())?,
            None => saved_cwd,
        };
        let result = self.start_process(&entry, cwd, None, Vec::new());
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
        // The process may have ended on its own in the meantime, and its
        // exit has then already removed the session and said so.
        if state.sessions.remove(&id).is_some() {
            state.order.retain(|other| *other != id);
            Self::broadcast(&state, Update::SessionRemoved { session: id });
            self.save(&state);
        }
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

    /// The person moved a row of the list (S3). The order is written down
    /// and goes to every window whole.
    pub fn reorder(&self, id: SessionId, index: u32) -> Result<(), CallError> {
        let mut state = self.state.lock().unwrap();
        let Some(from) = state.order.iter().position(|other| *other == id) else {
            return Err(CallError::new(ErrorCode::NoSuchSession));
        };
        state.order.remove(from);
        let to = (index as usize).min(state.order.len());
        state.order.insert(to, id);
        let order = state.order.clone();
        Self::broadcast(&state, Update::SessionsReordered { order });
        self.save(&state);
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
                // The title is never a name (S4): it goes out as Meta, and the
                // list is not repainted for it.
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
            // The leading process ended on its own: the session goes, with
            // its output and its tab (DM10).
            Event::Exited(_) => {
                let mut state = self.state.lock().unwrap();
                // Shutdown's SIGHUP is not a natural exit: the record stays
                // so that the next daemon brings the session back (DM13).
                if state.shutting_down || !state.sessions.contains_key(&id) {
                    return;
                }
                {
                    let mut meta = entry.meta.lock().unwrap();
                    meta.agent = None;
                    meta.agent_run = None;
                    meta.agent_watch = None;
                    meta.mouse = false;
                }
                state.sessions.remove(&id);
                if state.order.contains(&id) {
                    state.order.retain(|other| *other != id);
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
        // Canonical once, on the way in (A11). A folder that cannot be
        // resolved is not a folder we were told about: the last good one stays.
        let Some(cwd) = canonical(&reported) else { return };
        {
            let mut meta = entry.meta.lock().unwrap();
            if meta.cwd == cwd {
                return;
            }
            meta.cwd = cwd;
        }
        // The folder is the name unless a prompt or a person gave another
        // (S4), so the list hears of every settled move.
        self.changed(entry);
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

    // ------------------------------------------------------------ agents (S7, S8)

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
    /// and that is what is shown (S8).
    fn presence(&self, entry: &Arc<Entry>, comm: &str) {
        // An adapter's CLI name is also its process name: the shim `exec`s it.
        let known = molf_agents::Agent::from_name(comm);
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            match (known, meta.agent.as_ref()) {
                (Some(agent), None) => {
                    meta.agent = Some(AgentInfo { name: agent.name().to_string(), state: AgentState::Unknown, what: None, seen: true });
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
    /// a waiting agent is what ends "waiting" (S8).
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
            // now (S8).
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
            let mut agent = before.clone().filter(|a| a.name == event.agent.name()).unwrap_or(AgentInfo {
                name: event.agent.name().to_string(),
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
                    // only the cleaned first words are kept (S4).
                    if names_from_prompt && !meta.named_this_run {
                        meta.named_this_run = true;
                        if let Some(name) = names::from_prompt(&text) {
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
                    // attention (S11): `seen` survives a repeated hook.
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
                        agent: event.agent, run: event.run.clone(), signal: Signal::Ended,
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
        if let Some(pending) = state.pending_windows.remove(request_id) {
            Self::reply_to(&state, pending.requester, pending.reply_id, CallResult::Ok);
        }
    }

    fn reply_to(state: &State, client: u64, reply_id: u32, result: CallResult) {
        if let Some(slot) = state.clients.get(&client) {
            slot.outbox.reply(reply_id, result);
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

    /// Leaves when there is nothing to keep alive: no living pty and no
    /// client (DM3). Naturally exited sessions are already gone (DM10).
    pub fn consider_idle_exit(self: &Arc<Self>) {
        let hub = Arc::downgrade(self);
        self.clock.after(self.config().idle_exit, move || {
            let Some(hub) = hub.upgrade() else { return };
            // Checked under the same lock a new client is counted under, so a
            // connection accepted a moment ago is never talking to a corpse.
            let state = hub.state.lock().unwrap();
            let idle = state.clients.is_empty() && !state.sessions.values().any(|e| e.has_process());
            if !idle {
                return;
            }
            hub.save(&state);
            drop(state);
            hub.leave();
        });
    }

    /// `Shutdown` (DM4): the sessions are written down as they are, ptys get
    /// SIGHUP, and the process ends once they are gone. The next daemon
    /// brings every one of them back as a clean shell (DM13).
    pub fn shutdown(self: &Arc<Self>) {
        if self.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        let entries = self.entries();
        {
            let mut state = self.state.lock().unwrap();
            state.shutting_down = true;
            // To everyone, subscribed or not: a client that sees this must
            // not start a new daemon (PR7).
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
            // it does not claim such a process ended (DM4, X3 in the archive).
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
        // Taken out first: the lock is not held while the listener finishes
        // the event it may be delivering into this hub.
        let hooks = self.hooks.lock().unwrap().take();
        if let Some(hooks) = hooks {
            hooks.shutdown();
        }
        self.drain_outboxes();
        eprintln!("molf daemon leaving");
        (self.exit.lock().unwrap())();
    }

    /// Gives every connection the chance to write what is queued for it —
    /// above all `ShuttingDown`, without which a window takes the end for a
    /// crash and starts a new daemon (PR7). Bounded: a client that stopped
    /// reading must not keep the daemon.
    fn drain_outboxes(&self) {
        let deadline = Instant::now() + DRAIN_WAIT;
        while Instant::now() < deadline {
            let queued = self.state.lock().unwrap().clients.values().any(|client| client.outbox.stats().0 > 0);
            if !queued {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// How long leaving waits for connections to write what is queued for them.
const DRAIN_WAIT: Duration = Duration::from_secs(1);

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

/// Random and below 2^53: see `SessionId`.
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

pub fn folder_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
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
        let (waker, _reader) = molf_platform::wake::pair().unwrap();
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
