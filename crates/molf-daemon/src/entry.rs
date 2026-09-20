//! One session: a lasting identity, the metadata the map shows, and — while
//! there is one — a pty with its engine (DM8).

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use molf_proto::{AgentInfo, Elsewhere, Lifecycle, Screen, SessionId, SessionInfo, WirePath};
use molf_session::Session;

use molf_proto::wake::Waker;

/// Where the session's folder was last learned from (T18). A shell that has
/// reported its folder itself is never second-guessed by polling `/proc` —
/// until a restart, when the new shell may have no integration at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CwdSource {
    #[default]
    Launch,
    Shell,
    Proc,
}

#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub incarnation: u32,
    pub user_name: Option<String>,
    pub prompt_name: Option<String>,
    pub default_name: Option<String>,
    pub cwd: PathBuf,
    pub launch_cwd: PathBuf,
    pub home: Option<PathBuf>,
    pub title: String,
    pub lifecycle: Lifecycle,
    pub cols: u16,
    pub rows: u16,
    pub agent: Option<AgentInfo>,
    pub elsewhere: Option<Elsewhere>,
    pub branch: Option<String>,
    pub history_lost: bool,
    pub colors: Option<(u32, u32)>,
    pub palette: Option<Vec<u32>>,
    pub cwd_source: CwdSource,
    /// A folder the shell reported that has not yet stayed put for the
    /// settle time, and the number of the report: a later report makes an
    /// earlier timer a no-op (P32).
    pub pending_cwd: Option<PathBuf>,
    pub cwd_generation: u64,
    /// What `/proc` said last time; two equal readings in a row are accepted.
    pub proc_candidate: Option<PathBuf>,
    /// Guards the "elsewhere" timer the same way.
    pub elsewhere_generation: u64,
    /// The first prompt of an agent run names the session once (P11).
    pub named_this_run: bool,
    /// Which launch of the agent the hooks we listen to belong to. `None`
    /// while an agent is known only by its process name.
    pub agent_run: Option<String>,
    pub(crate) agent_watch: Option<Arc<crate::process_watch::Watch>>,
    /// Ended or superseded runs cannot reopen through a delayed hook.
    /// In-memory only, cleared with the PTY incarnation.
    pub closed_agent_runs: std::collections::HashSet<String>,
    pub mouse: bool,
}

impl Meta {
    /// The ladder (P10): person > first prompt > folder.
    pub fn name(&self) -> String {
        self.user_name
            .clone()
            .or_else(|| self.prompt_name.clone())
            .or_else(|| self.default_name.clone())
            .unwrap_or_default()
    }
}

pub struct Watcher {
    pub client: u64,
    pub interactive: bool,
    pub waker: Weak<Waker>,
}

pub struct Entry {
    pub id: SessionId,
    pub ordinal: u32,
    pub meta: Mutex<Meta>,
    /// The pty and the engine. Stays after the process exits — that is what
    /// keeps the output readable until a restart or the daemon's own end
    /// (DM13). `None` for a session restored without a process.
    live: Mutex<Option<Arc<Session>>>,
    /// Set by the pty reader thread, cleared by the pump. The engine already
    /// knows what is dirty; this only says "worth asking".
    pub dirty: AtomicBool,
    /// Output since the daemon last looked at the foreground process.
    pub activity: AtomicBool,
    screen: Mutex<Arc<Screen>>,
    generation: AtomicU64,
    watchers: Mutex<Vec<Watcher>>,
}

impl Entry {
    pub fn new(id: SessionId, ordinal: u32, meta: Meta) -> Arc<Self> {
        Arc::new(Self {
            id,
            ordinal,
            meta: Mutex::new(meta),
            live: Mutex::new(None),
            dirty: AtomicBool::new(false),
            activity: AtomicBool::new(false),
            screen: Mutex::new(Arc::new(Screen::default())),
            generation: AtomicU64::new(0),
            watchers: Mutex::new(Vec::new()),
        })
    }

    pub fn live(&self) -> Option<Arc<Session>> {
        self.live.lock().unwrap().clone()
    }

    pub fn set_live(&self, session: Option<Arc<Session>>) {
        *self.live.lock().unwrap() = session;
        self.dirty.store(true, Ordering::Release);
    }

    pub fn incarnation(&self) -> u32 {
        self.meta.lock().unwrap().incarnation
    }

    pub fn has_process(&self) -> bool {
        self.meta.lock().unwrap().lifecycle.is_running() && self.live().is_some_and(|s| s.is_alive())
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn screen(&self) -> Arc<Screen> {
        self.screen.lock().unwrap().clone()
    }

    pub fn publish(&self, screen: Screen) {
        *self.screen.lock().unwrap() = Arc::new(screen);
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.wake_watchers();
    }

    pub fn wake_watchers(&self) {
        let mut watchers = self.watchers.lock().unwrap();
        watchers.retain(|w| match w.waker.upgrade() {
            Some(waker) => {
                waker.wake();
                true
            }
            None => false,
        });
    }

    pub fn add_watcher(&self, watcher: Watcher) {
        let mut watchers = self.watchers.lock().unwrap();
        watchers.retain(|w| w.client != watcher.client && w.waker.strong_count() > 0);
        watchers.push(watcher);
    }

    pub fn remove_watcher(&self, client: u64) {
        self.watchers.lock().unwrap().retain(|w| w.client != client);
    }

    pub fn is_attached(&self) -> bool {
        self.watchers.lock().unwrap().iter().any(|w| w.interactive && w.waker.strong_count() > 0)
    }

    pub fn info(&self) -> SessionInfo {
        let meta = self.meta.lock().unwrap();
        let live = self.live();
        SessionInfo {
            id: self.id,
            ordinal: self.ordinal,
            incarnation: meta.incarnation,
            name: meta.name(),
            user_name: meta.user_name.clone(),
            cwd: WirePath::new(meta.cwd.clone()),
            home: meta.home.clone().map(WirePath::new),
            title: meta.title.clone(),
            cols: meta.cols,
            rows: meta.rows,
            lifecycle: meta.lifecycle.clone(),
            foreground: live
                .as_ref()
                .filter(|s| s.is_alive())
                .and_then(|s| s.foreground())
                .map(|f| f.comm),
            agent: meta.agent.clone(),
            elsewhere: meta.elsewhere.clone(),
            branch: meta.branch.clone(),
            history_lost: meta.history_lost,
            attached: self.is_attached(),
            bytes: live.map(|s| s.meta().bytes).unwrap_or(0),
        }
    }
}
