//! One session: a lasting identity, the metadata the list shows, and — while
//! there is one — a pty with its engine (DM6).

use std::{
    path::Path,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::Instant,
};

use molf_platform::wake::Waker;
use molf_proto::{Lifecycle, Screen, SessionId, SessionInfo, WirePath};
use molf_session::Session;

use crate::{agent::AgentTrack, cwd::CwdTrack};

#[derive(Debug, Default)]
pub struct Meta {
    pub user_name: Option<String>,
    pub agent_name: Option<String>,
    pub cwd: CwdTrack,
    pub title: String,
    pub lifecycle: Lifecycle,
    pub cols: u16,
    pub rows: u16,
    pub agent: AgentTrack,
    /// See `SessionInfo::pinned`. Written only with the registry held: it
    /// decides the session's side of the list.
    pub pinned: bool,
    /// What a program here is told its colours are when it asks (T11): the
    /// theme of `Entry::theme_of`. Kept so that a restart of the process
    /// starts in it; not written down.
    pub theme: Option<molf_proto::Theme>,
    /// The session's own program and its arguments, as it was started:
    /// `None` is the shell. What a restored session starts again (D296).
    pub program: Option<String>,
    pub args: Vec<String>,
    /// The repository of the folder last asked about, and that folder:
    /// found again only when the folder changes (S12).
    pub repo: Option<(std::path::PathBuf, Option<molf_proto::Repo>)>,
    /// The TCP ports its processes listen on, as last looked at (D330).
    pub ports: Vec<molf_proto::ListeningPort>,
    pub queue: crate::queue::Queue,
    pub last_reply: Option<String>,
    /// The run working when an automatic account move was requested (D453).
    pub move_working_run: Option<String>,
    /// Startup owns the prompt until its one continuation finishes or cancels.
    pub restoring: bool,
    /// What the session was started as besides its program: Claude Code on
    /// OpenRouter (D459). Kept with it, never its key.
    pub profile: Option<crate::openrouter::Profile>,
}

impl Meta {
    /// The ladder (S4): person > agent > folder. The folder is the
    /// live one: it follows `cd`.
    pub fn name(&self) -> String {
        self.user_name.clone().or_else(|| self.agent_name.clone()).unwrap_or_else(|| folder_name(self.cwd.cwd()))
    }
}

pub fn folder_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub struct Watcher {
    pub client: u64,
    pub waker: Weak<Waker>,
    /// Rows this client wants around the viewport (`Attach::overscan`).
    pub overscan: u16,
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
    /// Which process is here now. Outside `meta` so that the pty reader can
    /// tell its own output from a replaced process's without a lock per
    /// chunk; written only with `meta` held, so a reader holding `meta` sees
    /// it settled.
    incarnation: AtomicU32,
    pub meta: Mutex<Meta>,
    /// The pty and the engine. `None` for a session whose process could not
    /// be started.
    live: Mutex<Option<Live>>,
    /// Set by the pty reader thread, cleared by whoever renders. The engine
    /// already knows what is dirty; this only says "worth asking".
    pub dirty: AtomicBool,
    /// Output since the daemon last looked at the foreground process.
    pub activity: AtomicBool,
    /// Monotonic activity order for cwd attribution ties (D420).
    pub last_active: AtomicU64,
    /// Output since the compressor last looked: the history may have grown
    /// (DM11). Whether it did, the engine's activity token says.
    pub history_touched: AtomicBool,
    /// The history was read back — scrolled, searched, copied, reflowed —
    /// since the compressor last looked. The token does not always say so:
    /// a read that moves no viewport restores pages without moving it.
    pub history_read: AtomicBool,
    /// The client that typed into this session last; 0 for nobody yet. A
    /// copy the program makes goes to that client's machine (OSC 52), not
    /// to whichever window happens to hold this machine's seat.
    pub last_typist: AtomicU64,
    /// Any person's input cancels startup automation in that terminal.
    pub input_epoch: AtomicU64,
    /// The client whose theme answers a program here (T11): who typed last,
    /// or started the session; 0 for nobody. Not `last_typist`, which a
    /// session's creator is not until it types.
    pub theme_of: AtomicU64,
    /// Held from clearing `dirty` to publishing. The pump thread renders, and
    /// so does a connection that must answer with the newest picture (a
    /// scroll, a search, an attach); without a turn each, the one that took
    /// the older snapshot could publish last and leave it current with
    /// `dirty` already cleared — a screen that stays stale until the next
    /// byte of output. Holds when the last picture was published, which is
    /// what paces this session (see `pump::FRAME`).
    render: Mutex<Option<Instant>>,
    published: Mutex<Published>,
    watchers: Mutex<Vec<Watcher>>,
    /// Submitted messages waiting for their turn (D291): a second one
    /// waits rather than pasting between the first one's text and its
    /// Enter.
    pub submits: Arc<Mutex<crate::submit::Submits>>,
    /// The agent's conversation as a chat, and who shows it (D292). Taken
    /// after `meta`, never before it, and nothing is taken while it is held.
    pub chat: Mutex<crate::chat::Chat>,
}

impl Entry {
    pub fn new(id: SessionId, meta: Meta) -> Arc<Self> {
        Arc::new(Self {
            id,
            incarnation: AtomicU32::new(0),
            meta: Mutex::new(meta),
            live: Mutex::new(None),
            dirty: AtomicBool::new(false),
            activity: AtomicBool::new(false),
            last_active: AtomicU64::new(next_activity()),
            history_touched: AtomicBool::new(false),
            history_read: AtomicBool::new(false),
            last_typist: AtomicU64::new(0),
            input_epoch: AtomicU64::new(0),
            theme_of: AtomicU64::new(0),
            render: Mutex::new(None),
            published: Mutex::new(Published::default()),
            watchers: Mutex::new(Vec::new()),
            submits: Arc::default(),
            chat: Mutex::default(),
        })
    }

    pub fn live(&self) -> Option<Arc<Session>> {
        self.live.lock().unwrap().as_ref().map(|live| live.session.clone())
    }

    pub fn mark_active(&self) {
        self.last_active.fetch_max(next_activity(), Ordering::Relaxed);
    }

    pub fn incarnation(&self) -> u32 {
        self.incarnation.load(Ordering::Acquire)
    }

    /// The next incarnation, counted with `meta` held (see `incarnation`).
    pub fn next_incarnation(&self, _meta: &mut Meta) -> u32 {
        self.incarnation.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// The process of `incarnation` draws here from now on. Its incarnation
    /// travels with it: the pump stamps pictures with the process that drew
    /// them, not with whatever `meta` says by the time they are published.
    pub fn set_live(&self, session: Arc<Session>, incarnation: u32) {
        *self.live.lock().unwrap() = Some(Live { session, incarnation });
        self.dirty.store(true, Ordering::Release);
    }

    /// No process draws here: the one of the current incarnation could not
    /// be started. Whatever an earlier one left is let go with it rather than
    /// kept under a number that is no longer its own.
    pub fn clear_live(&self) {
        *self.live.lock().unwrap() = None;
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
        let mut turn = self.render.lock().unwrap();
        self.render_in_turn(&mut turn);
    }

    /// As `render`, but no sooner than one frame after this session's last
    /// picture: the pump's pace. Returns when to come back for a picture
    /// held back.
    pub fn render_paced(&self, now: Instant) -> Option<Instant> {
        let mut turn = self.render.lock().unwrap();
        if let Some(due) = turn.map(|last| last + crate::pump::FRAME).filter(|&due| due > now)
            && self.dirty.load(Ordering::Acquire)
            && self.has_watchers()
        {
            return Some(due);
        }
        self.render_in_turn(&mut turn);
        None
    }

    fn render_in_turn(&self, last: &mut Option<Instant>) {
        if !self.has_watchers() || !self.dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let Some((session, incarnation)) =
            self.live.lock().unwrap().as_ref().map(|live| (live.session.clone(), live.incarnation))
        else {
            return;
        };
        let mut screen = crate::convert::to_screen(session.frame_snapshot(self.overscan()));
        {
            let mut published = self.published.lock().unwrap();
            screen.share_rows_with(&published.screen);
            *published = Published { generation: published.generation + 1, incarnation, screen: Arc::new(screen) };
        }
        *last = Some(Instant::now());
        self.wake_watchers();
    }

    /// Rendered for the client that wants the most; each is sent its share.
    fn overscan(&self) -> u16 {
        self.watchers.lock().unwrap().iter().map(|w| w.overscan).max().unwrap_or(0)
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

    /// The rows a watcher wants around the viewport changed with its size.
    pub fn set_overscan(&self, client: u64, overscan: u16) {
        if let Some(watcher) = self.watchers.lock().unwrap().iter_mut().find(|w| w.client == client) {
            watcher.overscan = overscan;
        }
    }

    pub fn remove_watcher(&self, client: u64) {
        self.watchers.lock().unwrap().retain(|w| w.client != client);
    }

    pub fn info(&self) -> SessionInfo {
        let mut meta = self.meta.lock().unwrap();
        let cwd = meta.cwd.cwd().to_path_buf();
        let repo = match &meta.repo {
            Some((folder, repo)) if *folder == cwd => repo.clone(),
            _ => {
                let repo = crate::repo::resolve(&cwd);
                meta.repo = Some((cwd, repo.clone()));
                repo
            }
        };
        SessionInfo {
            id: self.id,
            incarnation: self.incarnation(),
            name: meta.name(),
            user_name: meta.user_name.clone(),
            cwd: WirePath::new(meta.cwd.cwd()),
            title: meta.title.clone(),
            cols: meta.cols,
            rows: meta.rows,
            lifecycle: meta.lifecycle.clone(),
            agent: meta.agent.info().cloned(),
            pinned: meta.pinned,
            repo: repo.map(Box::new),
            ports: (!meta.ports.is_empty()).then(|| Box::new(meta.ports.iter().map(|p| p.port).collect())),
            port_details: (!meta.ports.is_empty()).then(|| Box::new(meta.ports.clone())),
            queued: meta.queue.preview(),
            last_reply: meta.last_reply.clone(),
        }
    }
}

fn next_activity() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
