//! One session: a lasting identity, the metadata the list shows, and — while
//! there is one — a pty with its engine (DM6).

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use molf_proto::{AgentInfo, Lifecycle, Screen, SessionId, SessionInfo, WirePath};
use molf_session::Session;

use molf_platform::wake::Waker;

/// Where the session's folder was last learned from (T14). A shell that has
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
    pub cwd: PathBuf,
    pub title: String,
    pub lifecycle: Lifecycle,
    pub cols: u16,
    pub rows: u16,
    pub agent: Option<AgentInfo>,
    pub history_lost: bool,
    pub colors: Option<(u32, u32)>,
    pub palette: Option<[u32; 16]>,
    pub cwd_source: CwdSource,
    /// A folder the shell reported that has not yet stayed put for the
    /// settle time, and the number of the report: a later report makes an
    /// earlier timer a no-op (T14).
    pub pending_cwd: Option<PathBuf>,
    pub cwd_generation: u64,
    /// What `/proc` said last time; two equal readings in a row are accepted.
    pub proc_candidate: Option<PathBuf>,
    /// The first prompt of an agent run names the session once (S4).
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
    /// The ladder (S4): person > first prompt > folder. The folder is the
    /// live one: it follows `cd`.
    pub fn name(&self) -> String {
        self.user_name.clone().or_else(|| self.prompt_name.clone()).unwrap_or_else(|| crate::hub::folder_name(&self.cwd))
    }
}

pub struct Watcher {
    pub client: u64,
    pub interactive: bool,
    pub waker: Weak<Waker>,
}

/// The picture a session last published, and what it is: which screen of the
/// session it is (`generation`) and which process drew it (`incarnation`).
/// Kept and handed out as one value: read apart, a publish between the reads
/// pairs one screen with another's number, and a restart sends the old
/// shell's picture out under the new shell's name.
#[derive(Clone, Default)]
pub struct Published {
    pub generation: u64,
    pub incarnation: u32,
    pub screen: Arc<Screen>,
}

/// The pty and the engine of one incarnation.
struct Live {
    session: Arc<Session>,
    incarnation: u32,
}

pub struct Entry {
    pub id: SessionId,
    pub ordinal: u32,
    pub meta: Mutex<Meta>,
    /// The pty and the engine. `None` for a session whose folder was gone
    /// when the daemon brought it back (DM13).
    live: Mutex<Option<Live>>,
    /// Set by the pty reader thread, cleared by whoever renders. The engine
    /// already knows what is dirty; this only says "worth asking".
    pub dirty: AtomicBool,
    /// Output since the daemon last looked at the foreground process.
    pub activity: AtomicBool,
    /// Held from clearing `dirty` to publishing. The pump thread renders, and
    /// so does a connection that must answer with the newest picture (a
    /// scroll, a search, an attach); without a turn each, the one that took
    /// the older snapshot could publish last and leave it current with
    /// `dirty` already cleared — a screen that stays stale until the next
    /// byte of output.
    render: Mutex<()>,
    published: Mutex<Published>,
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
            render: Mutex::new(()),
            published: Mutex::new(Published::default()),
            watchers: Mutex::new(Vec::new()),
        })
    }

    pub fn live(&self) -> Option<Arc<Session>> {
        self.live.lock().unwrap().as_ref().map(|live| live.session.clone())
    }

    /// The process of `incarnation` draws here from now on. Its incarnation
    /// travels with it: the pump stamps pictures with the process that drew
    /// them, not with whatever `meta` says by the time they are published.
    pub fn set_live(&self, session: Arc<Session>, incarnation: u32) {
        *self.live.lock().unwrap() = Some(Live { session, incarnation });
        self.dirty.store(true, Ordering::Release);
    }

    pub fn incarnation(&self) -> u32 {
        self.meta.lock().unwrap().incarnation
    }

    pub fn has_process(&self) -> bool {
        self.meta.lock().unwrap().lifecycle.is_running() && self.live().is_some_and(|s| s.is_alive())
    }

    pub fn generation(&self) -> u64 {
        self.published.lock().unwrap().generation
    }

    pub fn published(&self) -> Published {
        self.published.lock().unwrap().clone()
    }

    /// A new picture, if the engine has something new and somebody watches.
    ///
    /// A session nobody watches is not rendered at all: `dirty` stays set,
    /// and whoever attaches renders it then. Nobody else reads the picture.
    pub fn render(&self) {
        let _turn = self.render.lock().unwrap();
        if !self.has_watchers() || !self.dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let Some((session, incarnation)) =
            self.live.lock().unwrap().as_ref().map(|live| (live.session.clone(), live.incarnation))
        else {
            return;
        };
        let (frame, bar, revision) = session.frame_snapshot();
        let mut screen = crate::convert::to_screen(frame, bar, revision);
        {
            let mut published = self.published.lock().unwrap();
            screen.share_rows_with(&published.screen);
            *published = Published { generation: published.generation + 1, incarnation, screen: Arc::new(screen) };
        }
        self.wake_watchers();
    }

    fn has_watchers(&self) -> bool {
        !self.watchers.lock().unwrap().is_empty()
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
            history_lost: meta.history_lost,
            attached: self.is_attached(),
            bytes: live.map(|s| s.meta().bytes).unwrap_or(0),
        }
    }
}
