//! One session: a lasting identity, the metadata the list shows, and — while
//! there is one — a pty with its engine.

//!
//! The entry owns what it knows: nobody outside locks its metadata or sets
//! its flags. A caller asks for the thing that happened — a title, a prompt,
//! a resize — and the entry takes its lock once for the whole decision and
//! marks, on its own, what follows from it (a picture to draw again, a
//! record to write). What the entry cannot do — tell the windows, raise the
//! pump — it returns as a `bool` for the hub to act on.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use molf_platform::wake::Waker;
use molf_proto::{Lifecycle, ProgramNotice, Screen, SessionId, SessionInfo, Theme, WirePath};
use molf_session::{ImageInfo, ProgramStatus, Session, Size};

use crate::{
    agent::AgentTrack,
    cwd::{CwdTrack, ProcReading},
    names,
    pictures::{Encoded, Encoders, Missing, Png},
};

/// A piece asked for past the end of what there is: a client that counts
/// wrong, not a picture that went.
const NO_SUCH_BYTES: Missing = Missing::Failed("no such bytes in the picture");

/// `len` bytes of `bytes` from `offset`, if it has them.
fn cut(bytes: &[u8], offset: u64, len: u32) -> Option<Vec<u8>> {
    let start = usize::try_from(offset).ok()?;
    bytes.get(start..start.checked_add(len as usize)?).map(<[u8]>::to_vec)
}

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
    /// What a program here asked the person to see (OSC 9, 777),
    /// until a look; when the last one was said, for the rate; and whether
    /// a newer one waits for the end of that second.
    pub notice: Option<molf_proto::ProgramNotice>,
    pub notice_at: Option<std::time::Instant>,
    pub notice_held: bool,
    /// What a program here is told its colours are when it asks: the
    /// theme of `Entry::theme_of`. Kept so that a restart of the process
    /// starts in it; not written down.
    pub theme: Option<molf_proto::Theme>,
}

impl Meta {
    /// The ladder: person > agent > folder. The folder is the
    /// live one: it follows `cd`.
    pub fn name(&self) -> String {
        self.user_name.clone().or_else(|| self.agent_name.clone()).unwrap_or_else(|| folder_name(self.cwd.cwd()))
    }

    /// The name the session's agent gave the conversation, taken onto the
    /// ladder: the label of its own report when it gives one — any
    /// program that speaks the protocol — else what it put into the terminal
    /// title, for the programs known to put the name there. Returns whether
    /// the name changed. Called for every title and report, and an agent
    /// redraws often while it works: the same name again is no news.
    fn name_from_agent(&mut self, enabled: bool) -> bool {
        if !enabled {
            return false;
        }
        let Some(app) = self.agent.app() else { return false };
        let given = self.agent.title().or_else(|| names::agent_title(app, &self.title));
        let Some(name) = given.and_then(names::from_title) else { return false };
        if self.agent_name.as_ref() == Some(&name) {
            return false;
        }
        self.agent_name = Some(name);
        true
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

/// What became of a program's notice (`Entry::notice`).
#[derive(Debug, PartialEq, Eq)]
pub enum Noticed {
    /// Nothing to say now: the same words again, or a newer notice for a
    /// second whose end is already set.
    Quiet,
    /// The list hears of it now.
    Say,
    /// Within a second of the last one said: `Entry::notice_released` is
    /// due after this long.
    Hold(Duration),
}

/// What a new process is started with (`Entry::begin_incarnation`).
pub struct Begun {
    pub incarnation: u32,
    pub cols: u16,
    pub rows: u16,
    pub theme: Option<Theme>,
}

/// The pty and the engine of one incarnation.
struct Live {
    session: Arc<Session>,
    incarnation: u32,
}

pub struct Entry {
    pub id: SessionId,
    /// When the session was made, in nanoseconds of the clock: the list's
    /// order, kept by the holder across daemons, which need not agree
    /// on anything else.
    pub order: u64,
    /// A note to the holder is due within the second (`hub::holders`).
    note_due: AtomicBool,
    /// Which process is here now. Outside `meta` so that the pty reader can
    /// tell its own output from a replaced process's without a lock per
    /// chunk; written only with `meta` held, so a reader holding `meta` sees
    /// it settled.
    incarnation: AtomicU32,
    meta: Mutex<Meta>,
    /// The pty and the engine. `None` for a session whose process could not
    /// be started.
    live: Mutex<Option<Live>>,
    /// Set by the pty reader thread, cleared by whoever renders. The engine
    /// already knows what is dirty; this only says "worth asking".
    dirty: AtomicBool,
    /// Output since the daemon last looked at the foreground process.
    activity: AtomicBool,
    /// Output since the compressor last looked: the history may have grown.
    /// Whether it did, the engine's activity token says.
    history_touched: AtomicBool,
    /// The history was read back — scrolled, searched, copied, reflowed —
    /// since the compressor last looked. The token does not always say so:
    /// a read that moves no viewport restores pages without moving it.
    history_read: AtomicBool,
    /// The client that typed into this session last; 0 for nobody yet. A
    /// copy the program makes goes to that client's machine (OSC 52), not
    /// to whichever window happens to hold this machine's seat.
    last_typist: AtomicU64,
    /// The client whose theme answers a program here: who typed last,
    /// or started the session; 0 for nobody. Not `last_typist`, which a
    /// session's creator is not until it types.
    theme_of: AtomicU64,
    /// Held from clearing `dirty` to publishing. The pump thread renders, and
    /// so does a connection that must answer with the newest picture (a
    /// scroll, a search, an attach); without a turn each, the one that took
    /// the older snapshot could publish last and leave it current with
    /// `dirty` already cleared — a screen that stays stale until the next
    /// byte of output. Holds when the last picture was published, which is
    /// what paces this session (`render_paced`).
    render: Mutex<Option<Instant>>,
    published: Mutex<Published>,
    watchers: Mutex<Vec<Watcher>>,
    /// The session's pictures as PNG, for clients not on this machine:
    /// kept while the published screen has the picture.
    encoded: Arc<Encoded>,
    /// What tells the restore writer this session changed (`restore.rs`);
    /// `None` while sessions are not kept on disk. A lock on the output
    /// path, uncontended: it is replaced only when `sessions.restore` is
    /// turned on again.
    keeper: Mutex<Option<molf_restore::Handle>>,
}

impl Entry {
    pub fn new(id: SessionId, meta: Meta) -> Arc<Self> {
        let order = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_nanos() as u64)
            .unwrap_or(0);
        Self::with_order(id, meta, order)
    }

    /// A session made before this daemon — taken from its holder or brought
    /// back from disk — in the place it had.
    pub fn with_order(id: SessionId, meta: Meta, order: u64) -> Arc<Self> {
        Arc::new(Self {
            id,
            order,
            note_due: AtomicBool::new(false),
            incarnation: AtomicU32::new(0),
            meta: Mutex::new(meta),
            live: Mutex::new(None),
            dirty: AtomicBool::new(false),
            activity: AtomicBool::new(false),
            history_touched: AtomicBool::new(false),
            history_read: AtomicBool::new(false),
            last_typist: AtomicU64::new(0),
            theme_of: AtomicU64::new(0),
            render: Mutex::new(None),
            published: Mutex::new(Published::default()),
            watchers: Mutex::new(Vec::new()),
            encoded: Arc::default(),
            keeper: Mutex::new(None),
        })
    }

    /// A session the daemon before left with its holder: clients still know
    /// it by the incarnation that daemon had reached.
    pub fn taken_over(id: SessionId, meta: Meta, order: u64, incarnation: u32) -> Arc<Self> {
        let entry = Self::with_order(id, meta, order);
        entry.incarnation.store(incarnation, Ordering::Release);
        entry
    }

    // ------------------------------------------------------- what is kept

    pub fn set_keeper(&self, keeper: Option<molf_restore::Handle>) {
        *self.keeper.lock().unwrap() = keeper;
    }

    /// Its name, folder or size changed: worth writing to disk again.
    fn kept_changed(&self) {
        if let Some(keeper) = &*self.keeper.lock().unwrap() {
            keeper.changed();
        }
    }

    /// A note to the holder is owed from now on. Returns whether none was
    /// owed already: then the caller sets the timer that writes it.
    pub fn owe_note(&self) -> bool {
        !self.note_due.swap(true, Ordering::AcqRel)
    }

    /// Whether a note is owed and not written yet.
    pub fn note_owed(&self) -> bool {
        self.note_due.load(Ordering::Acquire)
    }

    /// The timer came: whatever changes from here on asks for a new note.
    pub fn note_taken(&self) {
        self.note_due.store(false, Ordering::Release);
    }

    /// The metadata, read under one lock: what a note to the holder or a
    /// record on disk is written from. Reading only — every change has a
    /// method of its own, so that what follows from it is not forgotten.
    pub fn read<R>(&self, read: impl FnOnce(&Meta) -> R) -> R {
        read(&self.meta.lock().unwrap())
    }

    // ------------------------------------------------------- the output path

    /// The program printed. The hot path, once per chunk: three flags and
    /// the keeper's uncontended lock, never `meta`.
    pub fn output(&self) {
        if let Some(keeper) = &*self.keeper.lock().unwrap() {
            keeper.output();
        }
        self.dirty.store(true, Ordering::Release);
        self.activity.store(true, Ordering::Release);
    }

    /// The picture is to be drawn again though the program printed nothing:
    /// a scroll, a search closed, a new palette. The caller raises the pump.
    pub fn invalidate(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    /// The history may have grown. Returns whether that is news to the
    /// compressor, which is then worth waking.
    pub fn touch_history(&self) -> bool {
        !self.history_touched.swap(true, Ordering::AcqRel)
    }

    /// The history was read back: scrolled, searched, copied, reflowed.
    pub fn mark_history_read(&self) {
        self.history_read.store(true, Ordering::Release);
    }

    /// The compressor's look: whether the history grew and whether it was
    /// read back since its last one.
    pub fn take_history_marks(&self) -> (bool, bool) {
        (self.history_touched.swap(false, Ordering::AcqRel), self.history_read.swap(false, Ordering::AcqRel))
    }

    /// Whether the history was touched or read since `take_history_marks`.
    pub fn history_marked(&self) -> bool {
        self.history_touched.load(Ordering::Acquire) || self.history_read.load(Ordering::Acquire)
    }

    // ------------------------------------------------------- who is here

    /// `client` typed here: a copy the program makes goes to its machine.
    pub fn typed_by(&self, client: u64) {
        self.last_typist.store(client, Ordering::Release);
    }

    pub fn last_typist(&self) -> u64 {
        self.last_typist.load(Ordering::Acquire)
    }

    /// The client whose theme answers a program here; 0 for nobody yet.
    pub fn theme_owner(&self) -> u64 {
        self.theme_of.load(Ordering::Acquire)
    }

    /// `client`'s theme answers a program here from now on. Returns
    /// whether the colours changed: then a frame may read otherwise — what
    /// of the palette is the program's own is told apart from the theme by
    /// value (`ghostty-vt`) — and the caller raises the pump.
    pub fn set_theme(&self, client: u64, theme: Theme) -> bool {
        self.theme_of.store(client, Ordering::Release);
        {
            let mut meta = self.meta.lock().unwrap();
            if meta.theme == Some(theme) {
                return false;
            }
            meta.theme = Some(theme);
        }
        if let Some(live) = self.live() {
            live.set_colors(crate::convert::to_rgb(theme.fg), crate::convert::to_rgb(theme.bg));
            live.set_palette(theme.ansi.map(crate::convert::to_rgb));
        }
        self.invalidate();
        true
    }

    /// How many bytes of pictures the session keeps per screen from now on;
    /// zero drops them and answers no program that asks. The
    /// picture may have lost its pictures: the caller raises the pump.
    pub fn set_image_storage(&self, bytes: u64) {
        if let Some(live) = self.live() {
            live.set_image_storage(bytes);
        }
        self.invalidate();
    }

    // ------------------------------------------------------- pictures

    /// The engine whose pictures are asked for. A session without one —
    /// its program could not be started — has no picture to call gone:
    /// "gone" is the engine's word, and a client that hears it asks again
    /// when the screen names the picture anew.
    fn engine(&self) -> Result<Arc<Session>, Missing> {
        self.live().ok_or(Missing::Failed("no terminal behind the session"))
    }

    /// What picture `key` of the screen on view is, for a client that
    /// takes the engine's bytes as they are.
    pub fn picture(&self, key: u64) -> Result<ImageInfo, Missing> {
        self.engine()?.image(key, |info, _| info).ok_or(Missing::Gone)
    }

    /// `len` of the picture's own bytes from `offset`, copied out under
    /// the engine's lock: found and read in one step, so they are this
    /// key's bytes or none.
    pub fn picture_piece(&self, key: u64, offset: u64, len: u32) -> Result<Vec<u8>, Missing> {
        let piece = self.engine()?.image(key, |_, pixels| cut(pixels, offset, len));
        piece.ok_or(Missing::Gone)?.ok_or(NO_SUCH_BYTES)
    }

    /// Picture `key` as PNG, to `then` once it is made — at once when it
    /// is kept. Whether the picture is there is asked of the engine, now
    /// and again by whoever makes the PNG: that no PNG of it is kept —
    /// dropped with a screen that for a frame was a full-screen program's
    /// — is no reason to call it gone.
    pub fn picture_png(
        &self,
        (key, who): (u64, u64),
        encoders: &Encoders,
        then: impl FnOnce(Result<Arc<Png>, Missing>) + Send + 'static,
    ) {
        let live = match self.engine() {
            Ok(live) if live.image(key, |_, _| ()).is_some() => live,
            Ok(_) => return then(Err(Missing::Gone)),
            Err(why) => return then(Err(why)),
        };
        let read = move || live.image(key, |info, pixels| (info, pixels.to_vec()));
        self.encoded.get((key, who), encoders, read, then);
    }

    /// `len` bytes of that PNG from `offset`, to `then`: from the one kept,
    /// or from one made for the asking.
    pub fn picture_png_piece(
        &self,
        picture: (u64, u64),
        (offset, len): (u64, u32),
        encoders: &Encoders,
        then: impl FnOnce(Result<Vec<u8>, Missing>) + Send + 'static,
    ) {
        self.picture_png(picture, encoders, move |png| {
            then(png.and_then(|png| cut(&png.bytes, offset, len).ok_or(NO_SUCH_BYTES)))
        });
    }

    /// Client `who` gave up picture `key`, or with no key every picture
    /// it asked for here: what was to be made for it alone is not made.
    pub fn picture_abandoned(&self, key: Option<u64>, who: u64) {
        self.encoded.abandon(key, who);
    }

    // ------------------------------------------------------- the process

    pub fn live(&self) -> Option<Arc<Session>> {
        self.live.lock().unwrap().as_ref().map(|live| live.session.clone())
    }

    pub fn incarnation(&self) -> u32 {
        self.incarnation.load(Ordering::Acquire)
    }

    /// A new process is about to start in `cwd`: the next incarnation, and
    /// what the one before left that is not the new one's.
    pub fn begin_incarnation(&self, cwd: PathBuf) -> Begun {
        let mut meta = self.meta.lock().unwrap();
        // Counted with `meta` held (see `incarnation`).
        let incarnation = self.incarnation.fetch_add(1, Ordering::AcqRel) + 1;
        meta.lifecycle = Lifecycle::Running;
        // The new shell may have no integration at all: its folder is
        // polled again until it speaks for itself.
        meta.cwd.restart(cwd);
        meta.agent.reset();
        // What the old program asked to see is not the new one's.
        meta.notice = None;
        meta.title.clear();
        Begun { incarnation, cols: meta.cols, rows: meta.rows, theme: meta.theme }
    }

    /// The process of `incarnation` draws here from now on. Its incarnation
    /// travels with it: the pump stamps pictures with the process that drew
    /// them, not with whatever `meta` says by the time they are published.
    pub fn set_live(&self, session: Arc<Session>, incarnation: u32) {
        *self.live.lock().unwrap() = Some(Live { session, incarnation });
        self.dirty.store(true, Ordering::Release);
    }

    /// The process of the current incarnation could not be started, and no
    /// process draws here. Whatever an earlier one left is let go with it
    /// rather than kept under a number that is no longer its own.
    pub fn start_failed(&self, reason: String) {
        *self.live.lock().unwrap() = None;
        self.meta.lock().unwrap().lifecycle = Lifecycle::Failed { reason };
        // The last picture stays for whoever looks, but not its pictures:
        // a screen names a picture for as long as an engine has it to
        // give, and there is no engine here any more. Left named, each
        // would be asked for, found missing, told anew and asked for
        // again, for as long as the tab is looked at.
        let mut published = self.published.lock().unwrap();
        if !published.screen.images.is_empty() {
            let screen = Screen { images: Vec::new(), ..(*published.screen).clone() };
            *published = Published {
                generation: published.generation + 1,
                incarnation: published.incarnation,
                screen: Arc::new(screen),
            };
            drop(published);
            self.wake_watchers();
        }
    }

    /// A process taken over from its holder draws here (`Entry::taken_over`).
    /// The size is the one its pty has; `cwd` is where it is, when no note
    /// said.
    pub fn set_adopted(&self, session: Arc<Session>, incarnation: u32, cwd: Option<PathBuf>) {
        {
            let mut meta = self.meta.lock().unwrap();
            let size = session.size();
            meta.cols = size.cols;
            meta.rows = size.rows;
            if let Some(cwd) = cwd {
                meta.cwd = CwdTrack::new(cwd);
            }
        }
        // The incarnation the listener was built with, not whatever `meta`
        // says by now: the entry is findable from `register` on, so a restart
        // could already have moved it (see `set_live`).
        self.set_live(session, incarnation);
    }

    /// The leading process ended on its own.
    pub fn process_exited(&self) {
        self.meta.lock().unwrap().agent.reset();
    }

    pub fn has_process(&self) -> bool {
        self.meta.lock().unwrap().lifecycle.is_running() && self.live().is_some_and(|s| s.is_alive())
    }

    // ------------------------------------------------------- what the list shows

    /// The size the session has: its terminal's own, cell and all, while
    /// it has one. Without a process there is no cell to have, and what
    /// the list remembers stands at the nominal one.
    pub fn size(&self) -> Size {
        if let Some(live) = self.live() {
            return live.size();
        }
        let meta = self.meta.lock().unwrap();
        Size::new(meta.cols, meta.rows)
    }

    /// The interactive client's geometry, its cell with it.
    pub fn resize(&self, size: Size) {
        let Size { cols, rows, cell } = size;
        if let Some(live) = self.live() {
            live.resize(cols, rows, cell);
        }
        let resized = {
            let mut meta = self.meta.lock().unwrap();
            let resized = (meta.cols, meta.rows) != (cols, rows);
            meta.cols = cols;
            meta.rows = rows;
            resized
        };
        if resized {
            self.kept_changed();
        }
        self.invalidate();
    }

    /// The person's name for the session; `None` or blank takes it off.
    pub fn rename(&self, name: Option<String>) {
        self.meta.lock().unwrap().user_name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        self.kept_changed();
    }

    /// The program set the terminal's title. Returns whether the session's
    /// name changed with it: the title itself is never a name, only
    /// the name the current agent put into it is.
    pub fn set_title(&self, title: String, names_from_agent: bool) -> bool {
        let mut meta = self.meta.lock().unwrap();
        meta.title = title;
        meta.name_from_agent(names_from_agent)
    }

    /// The person looked: the agent's state is seen, and a program's
    /// notice, having been seen, is gone. Returns whether anything changed.
    pub fn mark_seen(&self) -> bool {
        let mut meta = self.meta.lock().unwrap();
        meta.agent.mark_seen() | meta.notice.take().is_some()
    }

    /// A program asked the person to see `notice`. Said at most once per
    /// `every`: what comes sooner replaces the one held and goes out when
    /// that time is up.
    pub fn notice(&self, notice: ProgramNotice, now: Instant, every: Duration) -> Noticed {
        let mut meta = self.meta.lock().unwrap();
        if meta.notice.as_ref() == Some(&notice) {
            return Noticed::Quiet;
        }
        meta.notice = Some(notice);
        match meta.notice_at.map(|at| now.duration_since(at)).filter(|since| *since < every) {
            // The end of this second is set already, and says the newest.
            Some(_) if meta.notice_held => Noticed::Quiet,
            Some(since) => {
                meta.notice_held = true;
                Noticed::Hold(every - since)
            }
            None => {
                meta.notice_at = Some(now);
                Noticed::Say
            }
        }
    }

    /// The time a notice was held for is up: the newest one is said now.
    pub fn notice_released(&self, now: Instant) {
        let mut meta = self.meta.lock().unwrap();
        meta.notice_held = false;
        meta.notice_at = Some(now);
    }

    // ------------------------------------------------------- the folder

    /// The shell said where it is (OSC 7). Returns the number of this
    /// report, for `cwd_settled` once it has stayed put. Two calls and two
    /// locks on purpose: the settle time lies between them, and the number
    /// is what makes an overtaken report a no-op.
    pub fn cwd_reported(&self, path: PathBuf) -> u64 {
        self.meta.lock().unwrap().cwd.reported(path)
    }

    /// The folder of report `generation`, if no later report came since.
    pub fn cwd_settled(&self, generation: u64) -> Option<PathBuf> {
        self.meta.lock().unwrap().cwd.settled(generation)
    }

    /// The session is in `cwd`. Returns whether it moved.
    pub fn set_cwd(&self, cwd: PathBuf) -> bool {
        let moved = self.meta.lock().unwrap().cwd.set(cwd);
        if moved {
            self.kept_changed();
        }
        moved
    }

    /// Whether the foreground process is worth a look now: the program
    /// printed since the last look, or a folder read once waits for its
    /// second reading — and there is a process to look at.
    pub fn take_proc_look(&self) -> bool {
        let active = self.activity.swap(false, Ordering::AcqRel);
        let (waiting, running) = {
            let meta = self.meta.lock().unwrap();
            (meta.cwd.awaits_proc(), meta.lifecycle.is_running())
        };
        (active || waiting) && running && self.live().is_some_and(|s| s.is_alive())
    }

    /// One look at the kernel's idea of the folder: `read` is the folder of
    /// the shell in front, `None` when what is in front is no shell. A shell
    /// that has reported its folder itself is not second-guessed.
    pub fn proc_cwd(&self, read: Option<PathBuf>) -> ProcReading {
        let mut meta = self.meta.lock().unwrap();
        if meta.cwd.believes_shell() {
            return ProcReading::Nothing;
        }
        meta.cwd.proc_read(read)
    }

    // ------------------------------------------------------- the agent

    /// Whether `report` should say which process sends it: the caller looks
    /// the foreground process up only then. Apart from `agent_reported`
    /// because the look-up reads the process table, which is not done under
    /// the lock; the record decides again there.
    #[cfg(unix)]
    pub fn agent_wants_process(&self, report: &ProgramStatus) -> bool {
        self.meta.lock().unwrap().agent.wants_process(report)
    }

    /// A program reported its state (OSC 7501), with `front` in the
    /// foreground. Returns whether what the list shows changed.
    pub fn agent_reported(&self, report: &ProgramStatus, front: Option<u32>, names_from_agent: bool) -> bool {
        let mut meta = self.meta.lock().unwrap();
        meta.agent.reporting(report, front);
        let changed = meta.agent.status(report);
        // A title set before the first report — a resumed conversation
        // shows its name at once — is looked at again now that there is
        // an agent it can belong to.
        changed | meta.name_from_agent(names_from_agent)
    }

    /// A shell prompt began (OSC 133 A); `alive` says whether a process
    /// still exists. Returns whether what the list shows changed.
    pub fn prompt_began(&self, alive: impl Fn(u32) -> bool) -> bool {
        let mut meta = self.meta.lock().unwrap();
        let alive = meta.agent.process().is_some_and(alive);
        meta.agent.prompt(alive)
    }

    /// The reporting program is checked for having died without a word.
    /// Returns whether what the list shows changed. One lock from the
    /// question to the answer: a program that reports between the two would
    /// otherwise be the one declared gone.
    pub fn agent_died(&self, alive: impl Fn(u32) -> bool) -> bool {
        let mut meta = self.meta.lock().unwrap();
        let died = meta.agent.process().is_some_and(|pid| !alive(pid));
        died && meta.agent.gone()
    }

    // ------------------------------------------------------- the picture

    pub fn generation(&self) -> u64 {
        self.published.lock().unwrap().generation
    }

    pub fn published(&self) -> Published {
        self.published.lock().unwrap().clone()
    }

    /// The picture changed under a call that answers with it — a scroll, a
    /// search, an attach: drawn here rather than on the pump's next frame.
    pub fn render_now(&self) {
        self.invalidate();
        let mut turn = self.render.lock().unwrap();
        self.render_in_turn(&mut turn);
    }

    /// The pump's turn: a new picture, but no sooner than `frame` after this
    /// session's last one. The pace is the pump's, and it says what it is.
    /// Returns when to come back for a picture held back.
    pub fn render_paced(&self, now: Instant, frame: Duration) -> Option<Instant> {
        let mut turn = self.render.lock().unwrap();
        if let Some(due) = turn.map(|last| last + frame).filter(|&due| due > now)
            && self.dirty.load(Ordering::Acquire)
            && self.has_watchers()
        {
            return Some(due);
        }
        self.render_in_turn(&mut turn);
        None
    }

    /// A new picture, if the engine has something new and somebody watches.
    ///
    /// A session nobody watches is not rendered at all: `dirty` stays set,
    /// and whoever attaches renders it then. Nobody else reads the picture.
    fn render_in_turn(&self, last: &mut Option<Instant>) {
        if !self.has_watchers() || !self.dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let Some((session, incarnation)) =
            self.live.lock().unwrap().as_ref().map(|live| (live.session.clone(), live.incarnation))
        else {
            return;
        };
        let snapshot = session.frame_snapshot(self.overscan());
        // What the screen has no more of is nobody's to ask for.
        self.encoded.keep(&snapshot.pictures);
        let mut screen = crate::convert::to_screen(snapshot);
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
        let meta = self.meta.lock().unwrap();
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
            notice: meta.notice.clone().map(Box::new),
        }
    }
}

#[cfg(test)]
mod tests {
    use molf_proto::{CellPixels, Placement};

    use super::*;

    /// A screen names a picture only while an engine has it to give. A
    /// session whose program could not be started has no engine: its last
    /// screen stays, without its pictures, and asking for one of them is a
    /// failure — never "gone", which a client answers by asking again as
    /// soon as the screen names the picture anew.
    #[test]
    fn a_session_without_an_engine_names_no_pictures_and_calls_none_gone() {
        let entry = Entry::new(SessionId(1), Meta::default());
        let placed = Placement {
            image: 7,
            row: 0,
            col: 0,
            cols: 1,
            rows: 1,
            offset: (0, 0),
            size: (8, 16),
            source: (0, 0, 1, 1),
            z: 0,
            cell: CellPixels(8, 16),
        };
        let screen = Screen { images: vec![placed], cols: 80, ..Screen::default() };
        *entry.published.lock().unwrap() = Published { generation: 3, incarnation: 1, screen: Arc::new(screen) };

        entry.start_failed("no such program".into());
        let published = entry.published();
        assert!(published.screen.images.is_empty(), "the screen names no picture");
        assert_eq!((published.generation, published.screen.cols), (4, 80), "a new screen, otherwise the same");

        let failed = |answer: Result<(), Missing>| matches!(answer, Err(Missing::Failed(_)));
        assert!(failed(entry.picture(7).map(drop)), "{:?}", entry.picture(7));
        assert!(failed(entry.picture_piece(7, 0, 1).map(drop)));
        let (said, hears) = std::sync::mpsc::channel();
        entry.picture_png((7, 1), &Encoders::default(), move |png| {
            let _ = said.send(png.map(drop));
        });
        assert!(failed(hears.recv().unwrap()));
    }
}
