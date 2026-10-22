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
//! Three threads per session. One reads the pty and feeds the engine; one
//! writes to the pty from a queue, so that nobody else ever waits for a
//! program to read (`input`); one waits for the program to exit and tells the
//! reader. Callers come in on their own threads and meet the reader at the
//! engine's mutex, held for one operation at a time.

use std::{
    ffi::OsString,
    fs::File,
    io,
    os::{fd::AsRawFd, unix::ffi::OsStringExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

mod input;
mod mirror;

pub use ghostty_vt::{
    Cells, Compression, CursorShape, Direction, Frame, OptionAsAlt, Pos, Progress, ProgressState, Rgb, Scroll,
    Scrollbar, SearchMatch, Span, attrs,
};
use ghostty_vt::{Hooks, KeyEvent, NOMINAL_CELL_PIXELS, Renderer, SearchAnchor, Term};
pub use input::{InputError, Key, KeyAction, MAX_QUEUED_INPUT_BYTES, Mouse, MouseButton, MouseKind, mods};
use input::{InputQueue, write_queued};
use mirror::Mirrors;
pub use mirror::{Lost, MIRROR_LIMIT, Mirror, Mirrored, Wake};
use molf_hold::client::{self, Control, Held, Message, Next};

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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u64);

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
    Progress(Option<Progress>),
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

pub type Listener = Arc<dyn Fn(SessionId, Event) + Send + Sync>;

/// How to start a session.
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub login: bool,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub unset: Vec<String>,
    pub cols: u16,
    pub rows: u16,
    pub scrollback: usize,
    /// Default foreground and background, from the theme.
    pub colors: Option<(Rgb, Rgb)>,
    /// The sixteen ANSI colours, from the theme (T12).
    pub palette: Option<[Rgb; 16]>,
    /// Whether Option is Alt on macOS (T4); read by no other system.
    pub option_as_alt: OptionAsAlt,
    pub socket: PathBuf,
    pub incarnation: u32,
}

impl Launch {
    /// The user's shell, interactive because its stdin is a tty.
    pub fn shell(cwd: impl Into<PathBuf>) -> Self {
        Self {
            program: login_shell(),
            args: Vec::new(),
            login: false,
            cwd: cwd.into(),
            env: Vec::new(),
            unset: Vec::new(),
            cols: 80,
            rows: 24,
            scrollback: 10_000,
            colors: None,
            palette: None,
            option_as_alt: OptionAsAlt::default(),
            socket: default_socket(),
            incarnation: 1,
        }
    }
}

fn default_socket() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!("molf-hold-{}-{}.sock", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
}

static HOLDER: OnceLock<PathBuf> = OnceLock::new();

pub fn use_holder(exe: impl Into<PathBuf>) {
    let _ = HOLDER.set(exe.into());
}

fn holder_exe() -> io::Result<PathBuf> {
    HOLDER.get().cloned().map_or_else(std::env::current_exe, Ok)
}

const CHECKPOINT_BYTES: u64 = 1 << 20;
const CHECKPOINT_IDLE: Duration = Duration::from_secs(2);

pub use molf_platform::shell::login_shell;

/// What the engine has told us about the program so far. Kept outside the
/// engine so the sidebar and the state snapshot can read it without a lock on
/// the terminal.
#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub title: String,
    pub pwd: Option<PathBuf>,
    pub bytes: u64,
}

/// The process group that owns the terminal right now, from the kernel: the
/// shell at a prompt, or whatever it is running. This is how a session knows
/// an agent is present without the agent saying anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreground {
    pub pid: i32,
    pub comm: String,
    pub cwd: Option<PathBuf>,
    /// The group is the session's own leader's: the program the session was
    /// started with, not something it started.
    pub leader: bool,
}

impl Foreground {
    /// The command line as the person typed it, near enough: `npm run dev`
    /// says more in a question than `node`. The name where the system does
    /// not tell.
    pub fn command(&self) -> String {
        command_line(self.pid).filter(|line| !line.is_empty()).unwrap_or_else(|| self.comm.clone())
    }
}

#[cfg(target_os = "linux")]
fn command_line(pid: i32) -> Option<String> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let words: Vec<String> =
        raw.split(|b| *b == 0).filter(|w| !w.is_empty()).map(|w| String::from_utf8_lossy(w).into_owned()).collect();
    Some(words.join(" "))
}

/// `KERN_PROCARGS2`: the kernel's copy of what the process was started
/// with. Own processes only, which every program in a pty of ours is.
#[cfg(target_os = "macos")]
fn command_line(pid: i32) -> Option<String> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    // SAFETY: a three-int name, a size the kernel fills, no old value asked.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    let mut raw = vec![0u8; size];
    // SAFETY: `raw` holds `size` bytes, which is what the kernel asked for.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, raw.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    raw.truncate(size);
    // argc, the executable path, then the arguments, each NUL-terminated;
    // the path may be padded with more NULs than one.
    let argc = i32::from_ne_bytes(raw.get(..4)?.try_into().ok()?).max(0) as usize;
    let mut rest = &raw[4..];
    rest = &rest[rest.iter().position(|b| *b == 0)?..];
    rest = &rest[rest.iter().position(|b| *b != 0)?..];
    let words: Vec<String> = rest
        .split(|b| *b == 0)
        .take(argc)
        .filter(|w| !w.is_empty())
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .collect();
    Some(words.join(" "))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn command_line(_: i32) -> Option<String> {
    None
}

/// Columns and rows of a terminal. Never smaller than two by one: the engine
/// refuses a zero, and one column leaves no room for a wide character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self { cols: cols.max(2), rows: rows.max(1) }
    }

    /// What the program reads with TIOCGWINSZ. The pixel fields are the
    /// engine's nominal cell (see [`NOMINAL_CELL_PIXELS`]), computed wide:
    /// 8 × 8192 columns does not fit a u16.
    fn winsize(self) -> libc::winsize {
        let (width, height) = NOMINAL_CELL_PIXELS;
        let pixels = |cells: u16, per_cell: u32| u16::try_from(u32::from(cells) * per_cell).unwrap_or(u16::MAX);
        libc::winsize {
            ws_row: self.rows,
            ws_col: self.cols,
            ws_xpixel: pixels(self.cols, width),
            ws_ypixel: pixels(self.rows, height),
        }
    }
}

pub struct Session {
    pub id: SessionId,
    /// Everything the reader and writer threads touch too.
    shared: Arc<Shared>,
    /// Consumes the engine's dirty flags on update, so there is exactly one
    /// per terminal — it lives with the terminal, not with a view.
    renderer: Mutex<Renderer>,
    master: File,
    child: libc::pid_t,
    incarnation: u32,
    history_lost: bool,
    size: Mutex<Size>,
    /// Where the program was started: the answer of last resort to "where is
    /// it now".
    start_cwd: PathBuf,
    /// Where a search stands, so that "next" has something to be next to.
    search: Mutex<Option<SearchState>>,
}

/// The part of a session its threads share.
struct Shared {
    id: SessionId,
    listener: Listener,
    term: Mutex<Term>,
    /// Everything bound for the pty goes through here; see `input`.
    input: InputQueue,
    mirrors: Mirrors,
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
    exit: Mutex<Option<Exit>>,
    control: Control,
    fed: AtomicU64,
    checkpointed: AtomicU64,
    started: Instant,
    /// Milliseconds since `started`; an atomic so the reader thread never
    /// contends with the interface for it.
    last_output_ms: AtomicU64,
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
    Progress(Option<Progress>),
}

impl Shared {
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
                Reported::Progress(progress) => Event::Progress(progress),
            };
            self.emit(event);
        }
    }

    fn checkpoint(&self) {
        let sent = self.control.checkpoint_with(|| {
            let term = self.term.lock().unwrap();
            let fed = self.fed.load(Ordering::Acquire);
            term.snapshot().ok().map(|blob| (fed, blob))
        });
        match sent {
            Ok(Some(fed)) => self.checkpointed.store(fed, Ordering::Release),
            Ok(None) => {}
            Err(error) => tracing::debug!(session = self.id.0, "no checkpoint: {error}"),
        }
    }

    fn end(&self, exit: Exit) {
        self.input.close();
        *self.exit.lock().unwrap() = Some(exit);
        self.emit(Event::Output);
        self.emit(Event::Exited(exit));
    }
}

fn exit_of(status: i32) -> Exit {
    if libc::WIFEXITED(status) {
        Exit::Code(libc::WEXITSTATUS(status))
    } else if libc::WIFSIGNALED(status) {
        Exit::Signal(libc::WTERMSIG(status))
    } else {
        Exit::Unknown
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
            shared.reported.lock().unwrap().push(item);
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
        if let Some(shared) = self.0.upgrade() {
            let _ = shared.input.push(bytes.to_vec());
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

    fn progress(&self, progress: Option<Progress>) {
        self.report(Reported::Progress(progress));
    }
}

/// A folder a program reported, and the machine it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// As written in the address; `None` for a bare path, which names no
    /// machine and is taken as this one.
    pub host: Option<String>,
    pub path: PathBuf,
}

impl Location {
    /// The path, if it is a path on this machine.
    pub fn here(self) -> Option<PathBuf> {
        self.host.as_deref().is_none_or(molf_platform::host::is_this_machine).then_some(self.path)
    }
}

/// OSC 7 carries a URI, OSC 9;9 and OSC 1337 a bare path. The URI is
/// `file://host/path` from most shell integrations and
/// `kitty-shell-cwd://host/path` from kitty's, which chose its own scheme so
/// that terminals mishandling `file://` hosts would ignore it. Any
/// `scheme://host/path` is read the same way. Which machine the host is, is
/// [`Location::here`]'s question, not the decoder's.
///
/// Bytes throughout: a directory name need not be UTF-8, and neither is
/// what a program sends obliged to be well formed.
pub fn decode_pwd(raw: &[u8]) -> Option<Location> {
    if raw.is_empty() {
        return None;
    }
    let (host, path) = match uri_rest(raw) {
        Some(rest) => {
            let slash = rest.iter().position(|&b| b == b'/')?;
            // A host that is not UTF-8 matches no name and stays foreign.
            let host = String::from_utf8_lossy(&percent_decode(&rest[..slash])).into_owned();
            (Some(host), percent_decode(&rest[slash..]))
        }
        None => (None, raw.to_vec()),
    };
    Some(Location { host, path: PathBuf::from(OsString::from_vec(path)) })
}

/// What follows `scheme://`, if `raw` starts with one.
fn uri_rest(raw: &[u8]) -> Option<&[u8]> {
    let at = raw.windows(3).position(|window| window == b"://")?;
    let scheme = &raw[..at];
    let valid =
        !scheme.is_empty() && scheme.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    valid.then(|| &raw[at + 3..])
}

/// `%XX` becomes the byte it names; a `%` not followed by two hex digits
/// stays as it is.
fn percent_decode(text: &[u8]) -> Vec<u8> {
    let hex = |at: usize| text.get(at).and_then(|&b| (b as char).to_digit(16));
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'%'
            && let (Some(high), Some(low)) = (hex(i + 1), hex(i + 2))
        {
            out.push((high * 16 + low) as u8);
            i += 3;
            continue;
        }
        out.push(text[i]);
        i += 1;
    }
    out
}

impl Session {
    /// Start the program on a new pty, owned by a holder that outlives this
    /// daemon (D184). An error means there is no program: it could not be
    /// found or executed, or its folder could not be entered.
    pub fn spawn(id: SessionId, launch: Launch, listener: Listener) -> io::Result<Self> {
        let size = Size::new(launch.cols, launch.rows);
        let spawn = client::Spawn {
            socket: &launch.socket,
            id: id.0,
            incarnation: launch.incarnation,
            cols: size.cols,
            rows: size.rows,
            login: launch.login,
            program: &launch.program,
            args: &launch.args,
        };
        let mut command = client::command(&holder_exe()?, &spawn);
        for name in &launch.unset {
            command.env_remove(name);
        }
        command.current_dir(&launch.cwd).envs(default_env(id)).envs(launch.env.iter().map(|(key, value)| (key, value)));
        let held = client::start(command)?;
        let session = Self::from_held(id, held, &launch, listener);
        session.shared.checkpoint();
        Ok(session)
    }

    /// Take over a holder a daemon before this one started: the program goes
    /// on, and the screen is what the holder's log replays to.
    pub fn adopt(id: SessionId, socket: &Path, launch: &Launch, listener: Listener) -> io::Result<Self> {
        let held = client::connect(socket)?;
        Ok(Self::from_held(id, held, launch, listener))
    }

    pub fn incarnation(&self) -> u32 {
        self.incarnation
    }

    pub fn history_lost(&self) -> bool {
        self.history_lost
    }

    fn from_held(id: SessionId, held: Held, launch: &Launch, listener: Listener) -> Self {
        let Held { hello, master, snapshot, tail, reader, control } = held;
        let fresh = || {
            let size = Size::new(launch.cols, launch.rows);
            let mut term = Term::new(size.cols, size.rows, launch.scrollback);
            term.resize(size.cols, size.rows);
            term
        };
        let (mut term, history_lost) = if snapshot.is_empty() {
            (fresh(), false)
        } else {
            match Term::restore(&snapshot, launch.scrollback) {
                Ok(term) => (term, false),
                Err(error) => {
                    tracing::warn!(session = id.0, "the holder's checkpoint does not decode: {error}");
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
        term.feed(&tail);
        let (cols, rows) = term.size();
        let meta = Meta { title: term.title(), pwd: decode_pwd(&term.pwd()).and_then(Location::here), bytes: 0 };
        let for_writer = master.try_clone().expect("a second handle on the master");
        let shared = Arc::new_cyclic(|weak| {
            term.set_hooks(Box::new(EngineHooks(weak.clone())));
            Shared {
                id,
                listener,
                term: Mutex::new(term),
                input: InputQueue::default(),
                mirrors: Mirrors::default(),
                meta: Mutex::new(meta),
                bytes: AtomicU64::new(0),
                reported: Mutex::new(Vec::new()),
                exit: Mutex::new(None),
                control,
                fed: AtomicU64::new(hello.end),
                checkpointed: AtomicU64::new(if snapshot.is_empty() { 0 } else { hello.base }),
                started: Instant::now(),
                last_output_ms: AtomicU64::new(0),
                silenced: AtomicBool::new(false),
            }
        });
        spawn_threads(&shared, for_writer, reader, hello.exit.map(exit_of));
        Self {
            id,
            shared,
            renderer: Mutex::new(Renderer::new()),
            master,
            child: hello.child,
            incarnation: hello.incarnation,
            history_lost,
            size: Mutex::new(Size { cols, rows }),
            start_cwd: launch.cwd.clone(),
            search: Mutex::new(None),
        }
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
        self.send(follow, |term| term.encode_key(&event))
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
        let (scrollbar, revision, above, below) = {
            let term = self.shared.term.lock().unwrap();
            renderer.update(&term);
            let scrollbar = term.scrollbar();
            let (fg, bg) = renderer.colours();
            let n = u64::from(overscan);
            let first = scrollbar.offset.saturating_sub(n);
            let above = term.rows_at(first, (scrollbar.offset - first) as usize, fg, bg);
            let below = if overscan == 0 {
                Vec::new()
            } else {
                term.rows_at(scrollbar.offset + scrollbar.len, overscan as usize, fg, bg)
            };
            (scrollbar, term.history_revision(), above, below)
        };
        Snapshot { frame: renderer.frame(), scrollbar, revision, above, below }
    }

    /// Both halves of a resize: the grid reflows, the program is told (W2).
    pub fn resize(&self, cols: u16, rows: u16) {
        let new = Size::new(cols, rows);
        let mut size = self.size.lock().unwrap();
        if *size == new {
            return;
        }
        *size = new;
        {
            let mut term = self.shared.term.lock().unwrap();
            term.resize(new.cols, new.rows);
            self.shared.mirrors.resize(new.cols, new.rows);
        }
        let ws = new.winsize();
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
        drop(size);
        self.shared.checkpoint();
    }

    pub fn size(&self) -> Size {
        *self.size.lock().unwrap()
    }

    pub fn mirror(&self, wake: Wake) -> Result<Arc<Mirror>, ghostty_vt::SnapshotError> {
        let term = self.shared.term.lock().unwrap();
        let mirror = Mirror::new(term.snapshot()?, wake);
        self.shared.mirrors.add(&mirror);
        Ok(mirror)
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

    /// True when OSC 133 marks say the cursor sits at a shell prompt.
    pub fn at_prompt(&self) -> bool {
        self.shared.term.lock().unwrap().cursor_at_prompt()
    }

    /// The theme changed under a running program.
    pub fn set_colors(&self, fg: Rgb, bg: Rgb) {
        self.shared.term.lock().unwrap().set_default_colors(fg, bg);
    }

    /// The sixteen ANSI colours of the theme (T12).
    pub fn set_palette(&self, palette: [Rgb; 16]) {
        self.shared.term.lock().unwrap().set_palette(palette);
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

    pub fn idle_for(&self) -> Duration {
        let last = Duration::from_millis(self.shared.last_output_ms.load(Ordering::Relaxed));
        self.shared.started.elapsed().saturating_sub(last)
    }

    /// Resolve the foreground group through the platform, so changing a shell's
    /// directory does not depend on that shell emitting OSC 7.
    pub fn foreground(&self) -> Option<Foreground> {
        let pgid = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        if pgid <= 0 {
            return None;
        }
        foreground_process(pgid).map(|foreground| Foreground { leader: pgid == self.child, ..foreground })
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
        if self.shared.exit.lock().unwrap().is_none() {
            let _ = self.shared.control.hang_up();
        }
    }

    /// The program ended and the session goes: the holder may leave.
    pub fn release(&self) {
        let _ = self.shared.control.release();
    }

    /// Lets go of the holder without ending anything, as a daemon that dies
    /// does: the next daemon adopts it.
    pub fn abandon(&self) {
        self.shared.silenced.store(true, Ordering::SeqCst);
        self.shared.input.close();
        self.shared.control.abandon();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.kill();
        self.release();
    }
}

fn default_env(id: SessionId) -> Vec<(String, String)> {
    vec![
        // No terminfo of our own ships, so the name every program knows.
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
        ("TERM_PROGRAM".to_string(), "molf".to_string()),
        ("TERM_PROGRAM_VERSION".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        ("MOLF_SESSION".to_string(), id.0.to_string()),
    ]
}

#[cfg(target_os = "linux")]
fn foreground_process(pid: libc::pid_t) -> Option<Foreground> {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).ok();
    Some(Foreground { pid, comm: comm.trim().to_string(), cwd, leader: false })
}

#[cfg(target_os = "macos")]
fn foreground_process(pid: libc::pid_t) -> Option<Foreground> {
    use std::{ffi::CStr, os::unix::ffi::OsStrExt};
    let mut name = [0u8; 1024];
    let count = unsafe { libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) };
    if count <= 0 {
        return None;
    }
    let comm = CStr::from_bytes_until_nul(&name).ok()?.to_string_lossy().into_owned();
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of_val(&info) as i32;
    let count = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    let cwd = if count == size {
        // The kernel ABI uses a fixed NUL-terminated byte path; non-UTF-8 names
        // must stay bytes until the UI boundary.
        let bytes = unsafe { std::slice::from_raw_parts(info.pvi_cdir.vip_path.as_ptr().cast::<u8>(), 1024) };
        CStr::from_bytes_until_nul(bytes).ok().map(|p| PathBuf::from(std::ffi::OsStr::from_bytes(p.to_bytes())))
    } else {
        None
    };
    Some(Foreground { pid, comm, cwd, leader: false })
}

fn spawn_threads(shared: &Arc<Shared>, writer_master: File, mut reader: client::Reader, exited: Option<Exit>) {
    let id = shared.id;
    let writer = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-in-{}", id.0))
        .spawn(move || write_queued(&writer.input, writer_master))
        .expect("pty writer thread");
    let shared = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-{}", id.0))
        .spawn(move || {
            if let Some(exit) = exited {
                return shared.end(exit);
            }
            read_from_holder(&shared, &mut reader);
        })
        .expect("pty reader thread");
}

fn read_from_holder(shared: &Shared, reader: &mut client::Reader) {
    loop {
        match reader.next(Some(CHECKPOINT_IDLE)) {
            Ok(Next::Message(Message::Out(bytes))) => {
                tracing::trace!(target: "molf_session::pty", session = shared.id.0, bytes = bytes.len(), head = ?String::from_utf8_lossy(&bytes[..bytes.len().min(80)]), "read");
                {
                    let mut term = shared.term.lock().unwrap();
                    term.feed(&bytes);
                    shared.mirrors.output(&bytes);
                    shared.fed.fetch_add(bytes.len() as u64, Ordering::AcqRel);
                }
                shared.bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                shared.last_output_ms.store(shared.started.elapsed().as_millis() as u64, Ordering::Relaxed);
                shared.deliver_reported();
                shared.emit(Event::Output);
                if shared.fed.load(Ordering::Acquire) - shared.checkpointed.load(Ordering::Acquire) >= CHECKPOINT_BYTES
                {
                    shared.checkpoint();
                }
            }
            Ok(Next::Message(Message::Exit(status))) => return shared.end(exit_of(status)),
            Ok(Next::Idle) => {
                if shared.fed.load(Ordering::Acquire) > shared.checkpointed.load(Ordering::Acquire) {
                    shared.checkpoint();
                }
            }
            Ok(Next::Closed) | Err(_) => return shared.end(Exit::Unknown),
        }
    }
}

/// Plain text of a frame, for tests and for the accessibility tree.
pub fn frame_text(frame: &Frame) -> String {
    frame
        .rows
        .iter()
        .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>().trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests;
