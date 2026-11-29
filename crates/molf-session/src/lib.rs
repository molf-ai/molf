//! Sessions: a pty, an engine and the events they produce, with no window in
//! sight.
//!
//! This is the seam the assembly exists to test. A session belongs to the
//! application, never to a window: a tab shows one, a window lists tabs, and
//! moving a tab is moving a reference. Everything that crosses this boundary —
//! keys, pastes and the mouse in, frames and events out, size, scrolling,
//! search — is what the daemon carries, which is why the crate knows nothing
//! about GPUI and nothing about the protocol either: its types are its own.
//!
//! The terminal — a pty on Linux and macOS, a pseudoconsole on Windows —
//! belongs to the session's holder (`molf-hold`), a process of its own that
//! outlives the daemon: the program lives on
//! through a restart or a crash, and the next daemon adopts it
//! ([`Session::connect`], [`Session::adopt`]). The screen stays the
//! daemon's — the holder keeps snapshots of it as blobs it does not read.
//!
//! Two threads per session. One reads the program's output and feeds the
//! engine; one writes to the pty from a queue, so that nobody else ever
//! waits for a program to read (`input`). Callers come in on their own
//! threads and meet the reader at the engine's mutex, held for one operation
//! at a time.

use std::{
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

mod input;
mod marks;
mod process;
mod pty;
mod pwd;
mod status;

pub use ghostty_vt::{
    Capture, CellPixels, Cells, Clipboard, Colour, Compression, CursorShape, Direction, Frame, ImageInfo,
    ImagePlacement, OptionAsAlt, PixelFormat, Pos, Rgb, Scroll, Scrollbar, SearchMatch, SourceRect, Span, attrs,
};
use ghostty_vt::{Hooks, KeyEvent, Renderer, SearchAnchor, Term};
use input::InputQueue;
pub use input::{InputError, Key, KeyAction, MAX_QUEUED_INPUT_BYTES, Mouse, MouseButton, MouseKind, mods};
pub use marks::MarkKind;
pub use molf_hold::client::Refused;
pub use process::Foreground;
pub use pty::{HoldPlace, Pending};
use pty::{Terminal, spawn_threads};
pub use pwd::{Location, decode_pwd};
pub use status::{ProgramStatus, StatusState};

/// One picture of a session and what it is drawn in: the viewport, where it
/// sits, which row numbering it speaks, and the rows around it.
pub struct Snapshot {
    pub frame: Frame,
    pub scrollbar: Scrollbar,
    pub revision: u64,
    /// Rows right above the viewport, oldest first; fewer than asked for near
    /// the top of history.
    pub above: Vec<Vec<Span>>,
    /// Rows right below it, when it is scrolled back; none at the bottom.
    pub below: Vec<Vec<Span>>,
    /// The marks on the rows above, on and below the viewport that come
    /// along, by absolute row (D330).
    pub marks: Vec<(u64, MarkKind)>,
    /// The pictures standing on any of those rows (D363), lower layers
    /// first, and the cell their pixels are counted in — read under the
    /// lock the rows were, so a picture never comes with rows it is not on.
    pub images: Vec<ImagePlacement>,
    pub cell: CellPixels,
    /// The key of every picture standing anywhere on the screen now, each
    /// once: what the screen can still be asked for ([`Session::image`]).
    /// Whoever keeps something made of a picture lets go of what is not
    /// among these.
    pub pictures: Vec<u64>,
}

/// The number a session's pty is told under, as the daemon hands it in.
/// Not the wire's `SessionId`: this crate knows no protocol, and a name of
/// its own keeps a reader from taking it for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PtyId(pub u64);

/// What a session tells the world. `Output` is a signal, not the data: the
/// bytes are already in the engine by the time it fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Output,
    Title(String),
    /// Decoded from OSC 7 / OSC 9;9 / OSC 1337; `None` when the shell cleared
    /// it or reported a folder on another machine (T13).
    Pwd(Option<PathBuf>),
    Bell,
    Notification {
        title: String,
        body: String,
    },
    /// A program reported its state (OSC 7501).
    Status(ProgramStatus),
    /// A shell prompt began (OSC 133 A): whatever ran before it is over.
    Prompt,
    /// The program put text on a clipboard (OSC 52); empty clears it.
    Clipboard {
        clipboard: Clipboard,
        text: String,
    },
    /// The daemon queued an answer to a query the program made — the
    /// engine's, or the status query's. Said once per chunk of output,
    /// after the chunk is counted in [`Session::fed`]: a daemon after this
    /// one must hear at once how far it need not answer again, or a crash
    /// within the second answers the program twice (docs/spec/daemon.md
    /// DM18).
    Answered,
    Exited(Exit),
}

/// How the program ended. Kept apart rather than folded into one number the
/// way a shell does (`128 + n`): exit 130 and death by SIGINT are different
/// facts, and "the kernel told us nothing" is not a code at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal(i32),
    /// The status could not be read: somebody else reaped the child.
    Unknown,
}

pub type Listener = Arc<dyn Fn(PtyId, Event) + Send + Sync>;

/// How to start a session.
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Taken out of the daemon's environment for this process.
    pub unset: Vec<String>,
    pub cols: u16,
    pub rows: u16,
    pub scrollback: usize,
    /// Bytes of pictures each screen keeps (kitty graphics, D363); zero
    /// turns the protocol off.
    pub image_storage: u64,
    /// Default foreground and background the program is told of, from a
    /// watcher's theme (T11).
    pub colors: Option<(Rgb, Rgb)>,
    /// The sixteen ANSI colours, likewise (T12).
    pub palette: Option<[Rgb; 16]>,
    /// Whether Option is Alt on macOS (T4); read by no other system.
    pub option_as_alt: OptionAsAlt,
    /// Where the session's holder lives and what it is.
    pub hold: HoldPlace,
    /// What the engine shows before the program's first byte: output
    /// brought back after a reboot (spec/daemon.md DM12d). Fed to the
    /// engine only — the program never sees it and nothing in it is
    /// answered — and before the first checkpoint, so the holder keeps it
    /// from the start.
    pub prelude: Vec<Prelude>,
}

/// One piece of a [`Launch::prelude`], in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prelude {
    /// Bytes for the engine, as if a program had printed them.
    Text(Vec<u8>),
    /// A mark on the row the cursor is on at this point.
    Mark(MarkKind),
}

impl Launch {
    /// The user's shell, interactive because its stdin is a tty, under a
    /// holder from `hold`.
    pub fn shell(cwd: impl Into<PathBuf>, hold: HoldPlace) -> Self {
        Self {
            program: login_shell(),
            args: Vec::new(),
            cwd: cwd.into(),
            env: Vec::new(),
            unset: Vec::new(),
            cols: 80,
            rows: 24,
            scrollback: 10_000,
            image_storage: 64 * 1024 * 1024,
            colors: None,
            palette: None,
            option_as_alt: OptionAsAlt::default(),
            hold,
            prelude: Vec::new(),
        }
    }
}

/// What a holder kept for the daemon: the last snapshot of the screen and
/// the output after it, from `base` on in the holder's numbering.
#[derive(Default)]
pub(crate) struct Kept {
    pub snapshot: Vec<u8>,
    pub tail: Vec<u8>,
    pub base: u64,
    /// Output between the snapshot and `base` is gone: the daemon before
    /// fell behind with its checkpoints and the holder's tail hit its cap.
    pub lost: bool,
}

/// A session taken over from a holder.
pub struct Adopted {
    pub session: Session,
    /// The snapshot the holder kept could not be read — another engine,
    /// garbage — or does not reach the tail, and the screen starts clean,
    /// a `Restored` mark without a time on its first row saying so (D330).
    /// A full-screen program is to be made to draw itself again.
    pub history_lost: bool,
}

/// The login shell — `molf_platform::system::login_shell`, where the window
/// reads it too (D231).
pub use molf_platform::system::login_shell;

/// Hold while starting a process with `std::process::Command` in a process
/// that also runs sessions: on Windows a child started while a holder starts
/// could inherit the pipe the holder answers on (`pty::spawn_guard`).
/// Nothing to guard on Unix, where every descriptor is close-on-exec from
/// birth.
pub fn spawn_guard() -> Option<std::sync::MutexGuard<'static, ()>> {
    pty::start_guard()
}

/// Chooses the ConPTY now, from the environment this process was started
/// with (`MOLF_CONPTY`). The daemon calls it before its environment becomes
/// the person's from the registry (D266), which knows nothing of molf's own
/// knobs: chosen later, at the first session, it found none and took the
/// system's (seen in the live layer on the stand). Nothing to choose on Unix.
pub fn choose_conpty() {
    pty::choose();
}

/// The folder of molf's own ConPTY that [`choose_conpty`] chose; `None` for
/// the system's, and always on Unix. The daemon copies what is in it for
/// its holders (spec/windows.md WIN9a).
pub fn conpty_dir() -> Option<PathBuf> {
    pty::chosen_conpty()
}

/// The environment a session starts from, before molf adds its own: the
/// daemon's on Unix — which is the login shell's (D208) — and on Windows the
/// person's as the registry has it at this moment (D266), so a program
/// installed after the daemon started is found by the next session.
pub fn base_environment() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    pty::base_environment()
}

/// What the engine has told us about the program so far. Kept outside the
/// engine so the sidebar and the state snapshot can read it without a lock on
/// the terminal.
#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub title: String,
    pub pwd: Option<PathBuf>,
    pub bytes: u64,
}

/// Columns and rows of a terminal, and the pixels of one cell of whoever
/// shows it (D363). Never smaller than two by one: the engine refuses a
/// zero, and one column leaves no room for a wide character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub cell: CellPixels,
}

impl Size {
    /// With the nominal cell: of a terminal no window has shown yet.
    pub fn new(cols: u16, rows: u16) -> Self {
        Self { cols: cols.max(2), rows: rows.max(1), cell: CellPixels::NOMINAL }
    }

    /// In `cell`, as far as a pty can say it: the grid in pixels is two
    /// sixteen-bit numbers there (`ws_xpixel`, `ws_ypixel`), and a cell too
    /// large for its grid to fit them is made the largest that does. The
    /// engine is given the same cell, so a program hears one size from
    /// both — the pty saturating at 65535 while `CSI 14 t` told the true
    /// product was two answers to one question.
    pub fn with_cell(self, cell: CellPixels) -> Self {
        let fit = |per_cell: u16, cells: u16| per_cell.min(u16::MAX / cells.max(1)).max(1);
        Self { cell: CellPixels { width: fit(cell.width, self.cols), height: fit(cell.height, self.rows) }, ..self }
    }
}

pub struct Session {
    pub id: PtyId,
    /// Everything the reader and writer threads touch too.
    shared: Arc<Shared>,
    /// Consumes the engine's dirty flags on update, so there is exactly one
    /// per terminal — it lives with the terminal, not with a view.
    renderer: Mutex<Renderer>,
    terminal: Terminal,
    size: Mutex<Size>,
    /// Where the program was started: the answer of last resort to "where is
    /// it now".
    start_cwd: PathBuf,
    /// Where a search stands, so that "next" has something to be next to.
    search: Mutex<Option<SearchState>>,
}

/// The part of a session its threads share.
struct Shared {
    id: PtyId,
    listener: Listener,
    /// Before the engine, so that they are dropped first: a tracked row
    /// freed while its terminal lives unregisters itself (D330).
    marks: Mutex<marks::Marks>,
    term: Mutex<Term>,
    /// Everything bound for the pty goes through here; see `input`.
    input: InputQueue,
    /// Title and working directory; `bytes` lives apart, in an atomic, so the
    /// reader never takes a lock to count.
    meta: Mutex<Meta>,
    bytes: AtomicU64,
    /// What the engine's hooks reported during the current `feed`. The hooks
    /// run inside a C callback with the terminal lock held; a listener called
    /// from there could panic across the FFI boundary (an abort), call back
    /// into the session (a deadlock) or take a lock of its own under ours (an
    /// ordering the daemon would have to know about). So the hooks only
    /// queue, and the reader delivers once the lock is released.
    reported: Mutex<Vec<Reported>>,
    /// Only the reader feeds it; a mutex because `Shared` is shared.
    status: Mutex<status::Scanner>,
    exit: Mutex<Option<Exit>>,
    /// Bytes of output fed to the engine, in the holder's numbering: what a
    /// snapshot covers. Counted under the engine lock.
    fed: AtomicU64,
    /// An answer went into the input queue during the current `feed`; told
    /// as [`Event::Answered`] once the chunk is counted.
    answered: AtomicBool,
    /// Output fed now is one the daemon before already acted on: no answer
    /// goes to the program and no event is told (DM13–DM20
    /// adoption).
    quiet: AtomicBool,
    /// Set by `kill`: whoever kills a session no longer wants to hear from
    /// it, and the reader thread must not wake anyone on its way out. GPUI's
    /// test scheduler treats a wake-up from a foreign thread as a failure,
    /// and that is how this was found.
    silenced: AtomicBool,
}

/// What a hook saw, still raw.
enum Reported {
    Title(String),
    Pwd(Vec<u8>),
    Bell,
    Notification { title: String, body: String },
    Clipboard { clipboard: Clipboard, text: String },
}

impl Shared {
    /// Bytes from the pty, into the scanner and then the engine. The answer
    /// to a status query is queued before the engine sees the DA1 behind it:
    /// a program that gets the DA1 answer first takes the protocol as
    /// unsupported. For the same reason of order, a chunk's status reports
    /// and prompt marks go out before its titles and folders: a title that
    /// names the conversation then finds the agent it belongs to already
    /// known (S4).
    fn feed(&self, bytes: &[u8]) {
        let mut found = Vec::new();
        self.status.lock().unwrap().scan(bytes, &mut found);
        for item in found {
            match item {
                status::Found::Query => {
                    if self.input.push(status::QUERY_REPLY.to_vec()).is_ok() {
                        self.answered.store(true, Ordering::Release);
                    }
                }
                status::Found::Status(report) => self.emit(Event::Status(report)),
                status::Found::Prompt => self.emit(Event::Prompt),
            }
        }
        {
            let mut term = self.term.lock().unwrap();
            term.feed(bytes);
            self.fed.fetch_add(bytes.len() as u64, Ordering::AcqRel);
        }
        self.bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        self.deliver_reported();
        // After `fed` has moved past the query: a note written on this
        // event covers it. The answer may still be in the queue, not yet
        // in the pty — a crash in those microseconds loses it rather than
        // doubles it; a note on a timer would leave a second for doubling.
        if self.answered.swap(false, Ordering::AcqRel) {
            self.emit(Event::Answered);
        }
    }

    /// Output a daemon before this one already read and answered: into the
    /// engine for the screen, and nowhere else. A reply reaching the
    /// program seconds late is garbage on its prompt; a notification or a
    /// bell told twice is a lie.
    fn feed_quietly(&self, bytes: &[u8]) {
        self.status.lock().unwrap().scan(bytes, &mut Vec::new());
        self.quiet.store(true, Ordering::SeqCst);
        {
            let mut term = self.term.lock().unwrap();
            term.feed(bytes);
            self.fed.fetch_add(bytes.len() as u64, Ordering::AcqRel);
        }
        self.quiet.store(false, Ordering::SeqCst);
        let reported = std::mem::take(&mut *self.reported.lock().unwrap());
        // Title and folder are state, not events: what they say now is kept.
        for item in reported {
            match item {
                Reported::Title(title) => self.meta.lock().unwrap().title = title,
                Reported::Pwd(raw) => self.meta.lock().unwrap().pwd = decode_pwd(&raw).and_then(Location::here),
                _ => {}
            }
        }
    }

    /// The one way out for events: nothing reaches the listener after a kill.
    fn emit(&self, event: Event) {
        if !self.silenced.load(Ordering::SeqCst) {
            (self.listener)(self.id, event);
        }
    }

    /// Deliver what the hooks queued. Called without the terminal lock.
    fn deliver_reported(&self) {
        let reported = std::mem::take(&mut *self.reported.lock().unwrap());
        for item in reported {
            let event = match item {
                Reported::Title(title) => {
                    self.meta.lock().unwrap().title = title.clone();
                    Event::Title(title)
                }
                Reported::Pwd(raw) => {
                    // A shell over ssh reports the remote folder. It is not a
                    // folder here, and not knowing is better than a wrong one:
                    // `cwd` then asks the kernel, which names the folder the
                    // ssh client runs in.
                    let path = decode_pwd(&raw).and_then(Location::here);
                    self.meta.lock().unwrap().pwd = path.clone();
                    Event::Pwd(path)
                }
                Reported::Bell => Event::Bell,
                Reported::Notification { title, body } => Event::Notification { title, body },
                Reported::Clipboard { clipboard, text } => Event::Clipboard { clipboard, text },
            };
            self.emit(event);
        }
    }
}

struct SearchState {
    query: String,
    hit: Pos,
    /// Row numbers are only good for the revision they were taken at.
    revision: u64,
}

/// Why a range could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// History moved since the rows were addressed; the same numbers now
    /// name other text, and handing that over would be worse than nothing.
    Stale,
    OutOfRange,
}

/// The engine's callbacks. They hold the session weakly because the engine,
/// and so the hooks, live inside it.
struct EngineHooks(Weak<Shared>);

impl EngineHooks {
    fn report(&self, item: Reported) {
        if let Some(shared) = self.0.upgrade() {
            let quiet = shared.quiet.load(Ordering::SeqCst);
            if !quiet || matches!(item, Reported::Title(_) | Reported::Pwd(_)) {
                shared.reported.lock().unwrap().push(item);
            }
        }
    }
}

impl Hooks for EngineHooks {
    fn write_pty(&self, bytes: &[u8]) {
        // This runs under the engine lock on the thread that reads the pty:
        // a blocking write here, to a program that is itself blocked writing
        // to us, is a deadlock with every other user of the lock in it. A
        // reply that does not fit in the queue is dropped; its program has
        // thirty-two megabytes of unread input and is not waiting for it.
        if let Some(shared) = self.0.upgrade()
            && !shared.quiet.load(Ordering::SeqCst)
            && shared.input.push(bytes.to_vec()).is_ok()
        {
            shared.answered.store(true, Ordering::Release);
        }
    }

    fn title_changed(&self, title: &str) {
        self.report(Reported::Title(title.to_string()));
    }

    fn pwd_changed(&self, pwd: &[u8]) {
        self.report(Reported::Pwd(pwd.to_vec()));
    }

    fn bell(&self) {
        self.report(Reported::Bell);
    }

    fn notification(&self, title: &str, body: &str) {
        self.report(Reported::Notification { title: title.to_string(), body: body.to_string() });
    }

    fn clipboard_write(&self, clipboard: Clipboard, text: &str) {
        self.report(Reported::Clipboard { clipboard, text: text.to_string() });
    }
}

impl Session {
    /// Start the program on a new pty. An error means there is no program:
    /// it could not be found or executed, or its folder could not be
    /// entered — the child's own failure comes back here, not as an exit.
    pub fn spawn(id: PtyId, launch: Launch, listener: Listener) -> io::Result<Self> {
        let size = Size::new(launch.cols, launch.rows);
        let (terminal, ends, kept) = Terminal::spawn(id, &launch, size)?;
        let session = Self::assemble(id, terminal, ends, kept, &launch, 0, listener).session;
        session.checkpoint();
        Ok(session)
    }

    /// Connects to the holder of a session a daemon before this one ran
    /// (DM18), waiting at most `within` for each part of its greeting.
    /// Nothing is taken yet: the caller looks at what it says first, and
    /// decides what becomes of a holder that refused.
    pub fn connect(socket: &std::path::Path, within: std::time::Duration) -> Result<Pending, Refused> {
        Terminal::connect(socket, within)
    }

    /// Takes the session over: the screen from the holder's snapshot, then
    /// its tail — up to `read_until` quietly, as the daemon before had
    /// already read it, and the rest as live output. `launch` gives the
    /// engine's settings and the size of a screen started clean; what it
    /// names to run is not run.
    pub fn adopt(
        pending: Pending,
        id: PtyId,
        launch: &Launch,
        read_until: u64,
        listener: Listener,
    ) -> io::Result<Adopted> {
        let (terminal, ends, kept) = Terminal::adopt(pending)?;
        let adopted = Self::assemble(id, terminal, ends, kept, launch, read_until, listener);
        adopted.session.checkpoint();
        Ok(adopted)
    }

    /// One session out of a terminal, its threads, and what its holder
    /// kept: the engine restored from the snapshot (or clean, when there is
    /// none or it cannot be read), the tail fed on top of it.
    fn assemble(
        id: PtyId,
        terminal: Terminal,
        ends: pty::Ends,
        kept: Kept,
        launch: &Launch,
        read_until: u64,
        listener: Listener,
    ) -> Adopted {
        let Kept { snapshot, tail, base, lost } = kept;
        let fresh = || {
            let size = Size::new(launch.cols, launch.rows);
            let mut term = Term::new(size.cols, size.rows, launch.scrollback);
            // The same cell the holder gave the pty it opened.
            term.resize(size.cols, size.rows, size.cell);
            term
        };
        let (snapshot, saved_marks) = marks::unwrap(&snapshot);
        let (mut term, history_lost) = if lost {
            // The snapshot ends before the tail begins: on top of it the
            // tail would draw into a screen it never saw.
            tracing::warn!(session = id.0, "the holder dropped output nobody checkpointed");
            (fresh(), true)
        } else if snapshot.is_empty() {
            (fresh(), false)
        } else {
            match Term::restore(snapshot, launch.scrollback) {
                Ok(term) => (term, false),
                Err(error) => {
                    tracing::warn!(session = id.0, "the holder's snapshot is not readable: {error}");
                    (fresh(), true)
                }
            }
        };
        if let Some((fg, bg)) = launch.colors {
            term.set_default_colors(fg, bg);
        }
        if let Some(palette) = launch.palette {
            term.set_palette(palette);
        }
        term.set_option_as_alt(launch.option_as_alt);
        // Here and not in `fresh`: a restored terminal has the engine's own
        // limit, not the one asked for.
        term.set_image_storage_limit(launch.image_storage);
        let (cols, rows) = term.size();
        // A terminal taken over keeps the cell of whoever showed it last:
        // the engine restored it, and the pty never lost it.
        let cell = term.cell_pixels().unwrap_or_default();
        let meta = Meta { title: term.title(), pwd: decode_pwd(&term.pwd()).and_then(Location::here), bytes: 0 };

        // Back on the rows they were on when the snapshot was taken, before
        // the tail moves anything; on a clean screen there is nothing to
        // hang them on.
        let kept_marks = if history_lost || snapshot.is_empty() { Vec::new() } else { saved_marks };
        let mut placed = marks::Marks::place(&term, kept_marks);
        // What was lost is said where it was lost, as restoring from disk
        // says it: a mark the viewer words, on a blank row above whatever
        // the program prints next — never text in the output, which a
        // search would find and the program never wrote (D330).
        if history_lost {
            placed.at_cursor(&term, MarkKind::Restored { written: None });
            term.feed(b"\r\n");
        }
        // Before the hooks are set and before the reader runs: no hook
        // answers a query in it, no event is told of it, and the program's
        // first output lands under it. `fed` stays where it is: these bytes
        // are not the holder's, and its numbering must not count them.
        for piece in &launch.prelude {
            match piece {
                Prelude::Text(bytes) => term.feed(bytes),
                Prelude::Mark(kind) => placed.at_cursor(&term, *kind),
            }
        }
        let shared = Arc::new_cyclic(|weak| {
            term.set_hooks(Box::new(EngineHooks(weak.clone())));
            Shared {
                id,
                listener,
                marks: Mutex::new(placed),
                term: Mutex::new(term),
                input: InputQueue::default(),
                meta: Mutex::new(meta),
                bytes: AtomicU64::new(0),
                reported: Mutex::new(Vec::new()),
                status: Mutex::new(status::Scanner::default()),
                exit: Mutex::new(None),
                fed: AtomicU64::new(base),
                answered: AtomicBool::new(false),
                quiet: AtomicBool::new(false),
                silenced: AtomicBool::new(false),
            }
        });
        let quiet = usize::try_from(read_until.saturating_sub(base)).unwrap_or(usize::MAX).min(tail.len());
        shared.feed_quietly(&tail[..quiet]);
        let loud = tail[quiet..].to_vec();
        spawn_threads(&shared, ends, loud);

        let session = Self {
            id,
            shared,
            renderer: Mutex::new(Renderer::new()),
            terminal,
            size: Mutex::new(Size::new(cols, rows).with_cell(cell)),
            start_cwd: launch.cwd.clone(),
            search: Mutex::new(None),
        };
        Adopted { session, history_lost }
    }

    /// Bytes for the program exactly as given, for a caller that has already
    /// decided what they are. Like every way in, it queues and returns.
    pub fn write(&self, bytes: &[u8]) -> Result<(), InputError> {
        self.shared.input.push(bytes.to_vec())
    }

    /// A key. The engine turns it into bytes by the modes the program set;
    /// the bytes may be none at all — a release, for a program that never
    /// asked for releases — and that is not an error.
    ///
    /// A press takes the viewport back to the bottom (DM12): whoever types
    /// wants to see what they type into.
    pub fn input_key(&self, key: &Key) -> Result<(), InputError> {
        let event = KeyEvent { key: &key.key, mods: key.mods, text: key.text.as_deref(), action: key.action };
        let follow = key.action != KeyAction::Release;
        self.send(follow, |term| pty::key_bytes(&key.key, key.mods, key.action, term.encode_key(&event)))
    }

    /// Text that came from no single key — a committed IME composition — as
    /// it is. No mode of any protocol changes what text is.
    pub fn input_text(&self, text: &str) -> Result<(), InputError> {
        self.send(true, |_| text.as_bytes().to_vec())
    }

    /// A paste, bracketed by the engine if the program enabled that. It is one
    /// item in the queue: the program gets all of it in one piece, or, when
    /// this returns an error, none of it (PR12).
    pub fn paste(&self, data: &[u8]) -> Result<(), InputError> {
        self.send(true, |term| term.encode_paste(data))
    }

    /// The mouse, for a program that turned a mouse mode on; for any other
    /// the engine encodes nothing and nothing is sent. Whether to call this
    /// at all is [`mouse_reporting`](Self::mouse_reporting)'s answer (T5).
    pub fn input_mouse(&self, mouse: &Mouse) -> Result<(), InputError> {
        self.send(false, |term| term.encode_mouse(&mouse.event()))
    }

    /// The terminal gained or lost focus. Sent on only to a program that
    /// asked for focus reports.
    pub fn input_focus(&self, focused: bool) -> Result<(), InputError> {
        self.send(false, |term| term.encode_focus(focused))
    }

    /// Encode under the engine lock and queue under it too, so that two
    /// callers cannot queue in the opposite order to the one they encoded in.
    /// Queueing never waits, which is what makes holding the lock over it
    /// harmless.
    fn send(&self, follow: bool, encode: impl FnOnce(&mut Term) -> Vec<u8>) -> Result<(), InputError> {
        let moved = {
            let mut term = self.shared.term.lock().unwrap();
            let bytes = encode(&mut term);
            self.shared.input.push(bytes)?;
            let away = follow && !term.scrollbar().at_bottom();
            if away {
                term.scroll(Scroll::Bottom);
            }
            away
        };
        // The picture changed although the program printed nothing, and the
        // caller, who only pressed a key, has no reason to suspect it.
        if moved {
            self.shared.emit(Event::Output);
        }
        Ok(())
    }

    /// Bytes accepted and not yet taken by the pty.
    #[cfg(test)]
    pub fn queued_input_bytes(&self) -> usize {
        self.shared.input.queued_bytes()
    }

    /// True while the program has a mouse mode on. A window learns it from
    /// the frame, [`Frame::mouse`].
    pub fn mouse_reporting(&self) -> bool {
        self.shared.term.lock().unwrap().mouse_reporting()
    }

    /// The current screen, from the engine's render state. The terminal lock
    /// is held for the update only; the walk over cells happens after it.
    pub fn frame(&self) -> Frame {
        self.frame_snapshot(0).frame
    }

    /// The row address space must describe the exact cells being published.
    /// Reading it after releasing the terminal lock races resize and eviction.
    ///
    /// `overscan` rows of history above the viewport and as many below it
    /// come along, read under the same lock: rows a client may show while
    /// its picture moves ahead of the daemon's. Read every time rather than
    /// kept: a hundred rows of 120 columns cost 0.2 ms (release,
    /// `ghostty-vt::measure_rows_at`), about a frame and a half, and a copy
    /// kept here would have to learn every way the engine renumbers,
    /// recolours or reflows them.
    pub fn frame_snapshot(&self, overscan: u16) -> Snapshot {
        let mut renderer = self.renderer.lock().unwrap();
        let (scrollbar, revision, above, below, marks, images, cell, pictures) = {
            let term = self.shared.term.lock().unwrap();
            renderer.update(&term);
            let scrollbar = term.scrollbar();
            let n = u64::from(overscan);
            let first = scrollbar.offset.saturating_sub(n);
            let above = term.rows_at(first, (scrollbar.offset - first) as usize);
            let below = if overscan == 0 {
                Vec::new()
            } else {
                term.rows_at(scrollbar.offset + scrollbar.len, overscan as usize)
            };
            // In the numbering of these rows, read under the same lock.
            let last = scrollbar.offset + scrollbar.len + n;
            let mut marks = self.shared.marks.lock().unwrap().on_view(&term);
            marks.retain(|(row, _)| (first..last).contains(row));
            // Every picture of the screen is walked — the engine has no
            // "those near here" — and those on the rows above are kept:
            // a session without pictures pays for an empty walk.
            let mut images = term.image_placements();
            let mut pictures: Vec<u64> = images.iter().map(|image| image.image).collect();
            pictures.sort_unstable();
            pictures.dedup();
            images.retain(|image| {
                image.row < last.min(i64::MAX as u64) as i64
                    && image.row.saturating_add(i64::from(image.rows)) > first as i64
            });
            let cell = term.cell_pixels().unwrap_or_default();
            (scrollbar, term.history_revision(), above, below, marks, images, cell, pictures)
        };
        Snapshot { frame: renderer.frame(), scrollbar, revision, above, below, marks, images, cell, pictures }
    }

    /// Both halves of a resize: the grid reflows, the program is told (W2).
    /// The cell is part of the size: a program that sizes a picture reads
    /// it from the pty or asks the engine, and both say the same.
    pub fn resize(&self, cols: u16, rows: u16, cell: CellPixels) {
        let new = Size::new(cols, rows).with_cell(cell);
        let mut size = self.size.lock().unwrap();
        if *size == new {
            return;
        }
        *size = new;
        self.shared.term.lock().unwrap().resize(new.cols, new.rows, new.cell);
        self.terminal.resize(new);
        drop(size);
        self.checkpoint();
    }

    /// The first half of telling the program its size changed: one row
    /// less, until [`Session::unnudge`] puts it back. Two halves because
    /// both at once undo each other before the program reads the size —
    /// ncurses and Ink draw again only when it really changed; herdr waits
    /// 30 ms between them. A full-screen program then draws itself over a
    /// screen that started clean.
    pub fn nudge(&self) {
        let size = *self.size.lock().unwrap();
        if size.rows > 1 {
            self.terminal.resize(Size { rows: size.rows - 1, ..size });
        }
    }

    /// The size back as the session has it — by then perhaps a client's
    /// newer one.
    pub fn unnudge(&self) {
        self.terminal.resize(*self.size.lock().unwrap());
    }

    /// The program's pid.
    pub fn child_id(&self) -> u32 {
        self.terminal.child_id()
    }

    /// Bytes of output the engine has read, in the holder's numbering: how
    /// far a daemon after this one need not read again with answers.
    pub fn fed(&self) -> u64 {
        self.shared.fed.load(Ordering::Acquire)
    }

    /// The screen, now, to the holder: a daemon after this one starts from
    /// it.
    pub fn checkpoint(&self) {
        self.terminal.checkpoint(&self.shared);
    }

    /// The daemon's description of the session, for the holder to keep.
    pub fn note(&self, blob: &[u8]) {
        self.terminal.note(blob);
    }

    /// The program has ended and the session goes: its holder may leave.
    pub fn release(&self) {
        self.terminal.release();
    }

    /// Let go of the program without ending it, as a daemon that leaves for
    /// another does: its holder keeps it for the next one. Nothing is heard
    /// from it after this.
    pub fn abandon(&self) {
        self.shared.silenced.store(true, Ordering::SeqCst);
        self.shared.input.close();
        self.terminal.abandon();
    }

    pub fn size(&self) -> Size {
        *self.size.lock().unwrap()
    }

    /// Case-insensitive search through history and screen. The same query
    /// again moves on to the next match in `direction`; a changed query
    /// starts from the match it stands on, so typing a longer word does not
    /// jump while it still fits; a first query starts from what is visible.
    /// A hit moves the viewport to show it and comes back in viewport
    /// coordinates. As with [`scroll`](Self::scroll), asking for a new frame
    /// afterwards is the caller's part.
    pub fn search(&self, query: &str, direction: Direction) -> Option<SearchMatch> {
        let mut term = self.shared.term.lock().unwrap();
        let mut state = self.search.lock().unwrap();
        let revision = term.history_revision();
        let anchor = match state.as_ref().filter(|state| state.revision == revision) {
            Some(standing) if standing.query == query => SearchAnchor::Past(standing.hit),
            Some(standing) => SearchAnchor::At(standing.hit),
            None => SearchAnchor::Viewport,
        };
        let found = term.search(query, anchor, direction);
        match (&found, state.as_mut()) {
            (Some(hit), _) => *state = Some(SearchState { query: query.to_string(), hit: hit.pos, revision }),
            // A miss keeps the place: deleting the letter that caused it
            // should find the word where it was left.
            (None, Some(standing)) => standing.query = query.to_string(),
            (None, None) => {}
        }
        found
    }

    /// The search is over: forget where it stood and go back to the bottom.
    pub fn search_close(&self) {
        *self.search.lock().unwrap() = None;
        self.shared.term.lock().unwrap().scroll(Scroll::Bottom);
    }

    /// Text between two cells, both inclusive, by absolute row — the row
    /// space of [`Scrollbar`]. Soft-wrapped rows come back as one line and
    /// trailing blanks are dropped (T6). `None` when the range is outside
    /// what the terminal holds.
    ///
    /// Row numbers age; [`read_text_at`](Self::read_text_at) is the form that
    /// notices.
    pub fn read_text(&self, start: impl Into<Pos>, end: impl Into<Pos>) -> Option<String> {
        self.shared.term.lock().unwrap().read_text(start.into(), end.into())
    }

    /// [`read_text`](Self::read_text) for rows addressed at a known
    /// [`history_revision`](Self::history_revision). The check and the read
    /// are one step under the engine lock: comparing first and reading after
    /// leaves a gap in which a busy program evicts a page, and the person
    /// copies text they never selected.
    pub fn read_text_at(&self, revision: u64, start: impl Into<Pos>, end: impl Into<Pos>) -> Result<String, ReadError> {
        let term = self.shared.term.lock().unwrap();
        if term.history_revision() != revision {
            return Err(ReadError::Stale);
        }
        term.read_text(start.into(), end.into()).ok_or(ReadError::OutOfRange)
    }

    /// Changes whenever absolute rows stop meaning what they meant: a resize,
    /// a cleared scrollback, a switch to or from the alternate screen, old
    /// history evicted by new. Eviction is noticed per read from the pty and
    /// per page of the engine, not per line.
    pub fn history_revision(&self) -> u64 {
        self.shared.term.lock().unwrap().history_revision()
    }

    /// Moves the viewport through history. The engine holds the position
    /// because the engine holds the history; a client's copy of the picture
    /// has nothing to scroll through, which is why this is a call and not a
    /// local act.
    /// The caller is responsible for asking for a new frame afterwards: the
    /// picture changed although the program printed nothing, and nothing here
    /// knows who is watching.
    pub fn scroll(&self, scroll: Scroll) {
        self.shared.term.lock().unwrap().scroll(scroll);
    }

    /// Changes when the history grew or a compressed page was read back:
    /// what restarts the wait before compressing (DM11).
    pub fn compression_activity(&self) -> u64 {
        self.shared.term.lock().unwrap().compression_activity()
    }

    /// One bounded step of compressing the history off screen. Holds the
    /// terminal for one page — about 130 µs — so output and input wait at
    /// most that long behind it.
    pub fn compress_step(&self) -> Compression {
        self.shared.term.lock().unwrap().compress_step()
    }

    pub fn scrollbar(&self) -> Scrollbar {
        self.shared.term.lock().unwrap().scrollbar()
    }

    /// The colours the program is told it has when it asks (T11): one
    /// watcher's, while each draws the screen in its own.
    pub fn set_colors(&self, fg: Rgb, bg: Rgb) {
        self.shared.term.lock().unwrap().set_default_colors(fg, bg);
    }

    /// The sixteen ANSI colours the program is told of when it asks (T12).
    pub fn set_palette(&self, palette: [Rgb; 16]) {
        self.shared.term.lock().unwrap().set_palette(palette);
    }

    /// A picture a snapshot named ([`ImagePlacement::image`]), lent for one
    /// look under the engine's lock: what it is and its pixels. `None`
    /// once the screen on view has no such picture — deleted, pushed out,
    /// sent again (which is another key), or left on the other screen. The
    /// look is one step with the finding: the pixels are those of this
    /// key or nothing, whatever the program does meanwhile.
    pub fn image<R>(&self, key: u64, read: impl FnOnce(ImageInfo, &[u8]) -> R) -> Option<R> {
        self.shared.term.lock().unwrap().image(key, read)
    }

    /// Bytes of pictures each screen keeps from now on (D363). Zero turns
    /// the protocol off and drops the pictures there are; the caller asks
    /// for a new frame, as after a scroll.
    pub fn set_image_storage(&self, bytes: u64) {
        self.shared.term.lock().unwrap().set_image_storage_limit(bytes);
    }

    pub fn meta(&self) -> Meta {
        let mut meta = self.shared.meta.lock().unwrap().clone();
        meta.bytes = self.shared.bytes.load(Ordering::Relaxed);
        meta
    }

    /// How the program ended; `None` while it runs.
    pub fn exit(&self) -> Option<Exit> {
        *self.shared.exit.lock().unwrap()
    }

    pub fn is_alive(&self) -> bool {
        self.exit().is_none()
    }

    /// Whether a shell with integration waits for a person on the line its
    /// prompt began (OSC 133); never on the alternate screen.
    pub fn at_prompt(&self) -> bool {
        self.shared.term.lock().unwrap().at_prompt_line()
    }

    /// Resolve the foreground group through the platform, so changing a shell's
    /// directory does not depend on that shell emitting OSC 7.
    pub fn foreground(&self) -> Option<Foreground> {
        self.terminal.foreground()
    }

    /// The working directory as best we know it: what the shell reported, or
    /// what the kernel says about the foreground process, or where we started.
    pub fn cwd(&self) -> PathBuf {
        if let Some(pwd) = self.meta().pwd {
            return pwd;
        }
        if let Some(cwd) = self.foreground().and_then(|fg| fg.cwd) {
            return cwd;
        }
        self.start_cwd.clone()
    }

    /// End the program and stop listening to it: once this returns, no event
    /// is delivered but one the reader was already in the middle of handing
    /// over.
    ///
    /// What is signalled is what the kernel signals when a real terminal
    /// hangs up: the session leader's process group and the foreground
    /// process group, SIGHUP and then SIGCONT, because a stopped job does not
    /// act on a hangup until it is continued. The leader alone would not do:
    /// `sh -c 'a; b'` dies of SIGHUP without passing it on, and `a`, in the
    /// same group, would keep the pty open. The foreground group is named
    /// separately because under an interactive shell it is a group of its
    /// own, and not every shell forwards a hangup to it.
    ///
    /// Background jobs hear of it only from their shell, and whatever left
    /// the session — `setsid`, `nohup`, `disown` — does not hear at all. That
    /// is the promise DM5 does not make, and SIGKILL is never sent: a program
    /// that handles SIGHUP is given the time it takes.
    pub fn kill(&self) {
        self.shared.silenced.store(true, Ordering::SeqCst);
        self.shared.input.close();
        // Held across the hangup: the reader records the end under this
        // lock, and a program it has seen end is not hung up after it. On
        // Unix the holder sends the signals, being the one that reaps; on
        // Windows the console is closed.
        let exit = self.shared.exit.lock().unwrap();
        if exit.is_some() {
            return;
        }
        self.terminal.hang_up();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // A no-op for a program that has exited: `kill` checks under the
        // lock the reaper writes under. One that has is the holder's to let
        // go of: it waits for a daemon's word after the end.
        self.kill();
        if self.exit().is_some() {
            self.terminal.release();
        }
    }
}

#[cfg(test)]
mod tests;
