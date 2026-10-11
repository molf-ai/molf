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
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStringExt, process::CommandExt},
    },
    path::PathBuf,
    process::Command,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

mod input;

pub use ghostty_vt::{
    Cells, Clipboard, Compression, CursorShape, Direction, Frame, OptionAsAlt, Pos, Rgb, Scroll, Scrollbar,
    SearchMatch, Span, attrs,
};
use ghostty_vt::{Hooks, KeyEvent, NOMINAL_CELL_PIXELS, Renderer, SearchAnchor, Term};
pub use input::{InputError, Key, KeyAction, MAX_QUEUED_INPUT_BYTES, Mouse, MouseButton, MouseKind, mods};
use input::{InputQueue, write_queued};
use molf_platform::wake::{self, Ready, WakeReader, Waker};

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
    /// The program put text on a clipboard (OSC 52); empty clears it.
    Clipboard {
        clipboard: Clipboard,
        text: String,
    },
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
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Taken out of the daemon's environment for this process.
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
}

impl Launch {
    /// The user's shell, interactive because its stdin is a tty.
    pub fn shell(cwd: impl Into<PathBuf>) -> Self {
        Self {
            program: login_shell(),
            args: Vec::new(),
            cwd: cwd.into(),
            env: Vec::new(),
            unset: Vec::new(),
            cols: 80,
            rows: 24,
            scrollback: 10_000,
            colors: None,
            palette: None,
            option_as_alt: OptionAsAlt::default(),
        }
    }
}

/// The login shell from the password database, then `$SHELL`, then `/bin/sh`.
///
/// Not `$SHELL` first, the way most terminals do it: `nix develop` exports
/// `SHELL` pointing at nixpkgs' plain `bash`, which is built **without
/// readline** — the prompt shows `\[` `\]` literally, `^L` does nothing and
/// input runs in canonical mode. The password entry is what the user chose.
pub fn login_shell() -> String {
    let mut buffer = vec![0u8; 16 * 1024];
    let mut passwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut passwd,
            buffer.as_mut_ptr() as *mut libc::c_char,
            buffer.len(),
            &mut result,
        )
    };
    if rc == 0 && !result.is_null() && !passwd.pw_shell.is_null() {
        let shell = unsafe { std::ffi::CStr::from_ptr(passwd.pw_shell) }.to_string_lossy().into_owned();
        if !shell.is_empty() && std::path::Path::new(&shell).exists() {
            return shell;
        }
    }
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".to_string())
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
    Clipboard { clipboard: Clipboard, text: String },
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
                Reported::Clipboard { clipboard, text } => Event::Clipboard { clipboard, text },
            };
            self.emit(event);
        }
    }

    /// Wait for the child without reaping it, then reap it under the lock
    /// `kill` signals under: between a reap and the note of it, the pid is
    /// free for the system to hand to a stranger.
    fn reap(&self, child: libc::pid_t) -> Exit {
        loop {
            wait_for_exit(child);
            let mut exit = self.exit.lock().unwrap();
            if let Some(code) = try_reap(child) {
                *exit = Some(code);
                return code;
            }
            // Still running: the wait above failed rather than saw an exit.
            // Recording an exit now would call a living program dead, so it
            // is waited for again, without the lock and not in a tight loop.
            drop(exit);
            std::thread::sleep(REAP_RETRY);
        }
    }
}

/// How long `reap` pauses before waiting again for a child it found running.
/// Only reached when `waitid` fails without the child having exited.
const REAP_RETRY: Duration = Duration::from_millis(50);

/// Blocks until the child has exited, leaving it a zombie (`WNOWAIT`) so
/// that the pid stays the child's until it is reaped. Returns whether that
/// was seen; a failure other than an interruption is not an exit.
fn wait_for_exit(child: libc::pid_t) -> bool {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::waitid(libc::P_PID, child as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
        if rc == 0 {
            return true;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return false;
        }
    }
}

/// The child's exit, if it has exited. WNOHANG: after `wait_for_exit` the
/// child is a zombie and this returns at once; if that wait failed — the
/// child is not ours to wait for — this must not block with the lock held
/// either. `None` is a child still running.
fn try_reap(child: libc::pid_t) -> Option<Exit> {
    loop {
        let mut status: libc::c_int = 0;
        let rc = unsafe { libc::waitpid(child, &mut status, libc::WNOHANG) };
        if rc == child {
            return Some(if libc::WIFEXITED(status) {
                Exit::Code(libc::WEXITSTATUS(status))
            } else if libc::WIFSIGNALED(status) {
                Exit::Signal(libc::WTERMSIG(status))
            } else {
                Exit::Unknown
            });
        }
        if rc == 0 {
            return None;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Some(Exit::Unknown);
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

    fn clipboard_write(&self, clipboard: Clipboard, text: &str) {
        self.report(Reported::Clipboard { clipboard, text: text.to_string() });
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
    /// Start the program on a new pty. An error means there is no program:
    /// it could not be found or executed, or its folder could not be
    /// entered — the child's own failure comes back here, not as an exit.
    pub fn spawn(id: SessionId, launch: Launch, listener: Listener) -> io::Result<Self> {
        let size = Size::new(launch.cols, launch.rows);
        let mut term = Term::new(size.cols, size.rows, launch.scrollback);
        if let Some((fg, bg)) = launch.colors {
            term.set_default_colors(fg, bg);
        }
        if let Some(palette) = launch.palette {
            term.set_palette(palette);
        }
        term.set_option_as_alt(launch.option_as_alt);
        term.resize(size.cols, size.rows);

        let (master, slave) = open_terminal(size)?;
        // Everything that can fail is done before the child exists: after,
        // an early return would leave it running with nobody to wait for it.
        let for_writer = master.try_clone()?;
        let for_reader = master.try_clone()?;
        let exit_heard = wake::pair()?;
        let child = start(id, &launch, slave)?;
        let shared = Arc::new_cyclic(|weak| {
            term.set_hooks(Box::new(EngineHooks(weak.clone())));
            Shared {
                id,
                listener,
                term: Mutex::new(term),
                input: InputQueue::default(),
                meta: Mutex::new(Meta::default()),
                bytes: AtomicU64::new(0),
                reported: Mutex::new(Vec::new()),
                exit: Mutex::new(None),
                started: Instant::now(),
                last_output_ms: AtomicU64::new(0),
                silenced: AtomicBool::new(false),
            }
        });
        spawn_threads(&shared, for_writer, for_reader, exit_heard, child);

        Ok(Self {
            id,
            shared,
            renderer: Mutex::new(Renderer::new()),
            master,
            child,
            size: Mutex::new(size),
            start_cwd: launch.cwd,
            search: Mutex::new(None),
        })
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
        self.shared.term.lock().unwrap().resize(new.cols, new.rows);
        let ws = new.winsize();
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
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
        // Held across the signals: the reader reaps the child under this
        // lock, so while it says "not exited" the pid is still the child's,
        // at worst a zombie, and cannot have become somebody else's.
        let exit = self.shared.exit.lock().unwrap();
        if exit.is_some() {
            return;
        }
        // The child called `setsid`, so its pid names its group as well.
        let mut groups = vec![self.child];
        let foreground = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        if foreground > 1 && foreground != self.child {
            groups.push(foreground);
        }
        for group in groups {
            unsafe {
                libc::killpg(group, libc::SIGHUP);
                libc::killpg(group, libc::SIGCONT);
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // A no-op for a program that has exited: `kill` checks under the
        // lock the reaper writes under.
        self.kill();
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

/// Start the program on the slave side of a pty, as the leader of a new
/// session with the pty as its controlling terminal — what `login_tty` does,
/// without doing it by hand after a raw `fork`.
///
/// `Command` is the point: between its fork and its exec it runs nothing
/// that allocates or takes a lock, which is all a child of a threaded daemon
/// may do; it resets SIGPIPE, which the Rust runtime ignores in the daemon,
/// and the signal mask to their defaults, so that `yes | head -1` ends
/// quietly as it does in any other terminal; and a program that cannot be
/// executed or a folder that cannot be entered comes back as an error
/// instead of a child that exits 127.
fn start(id: SessionId, launch: &Launch, slave: File) -> io::Result<libc::pid_t> {
    let mut command = Command::new(&launch.program);
    command
        .args(&launch.args)
        .current_dir(&launch.cwd)
        .envs(default_env(id))
        .envs(launch.env.iter().map(|(key, value)| (key, value)));
    for name in &launch.unset {
        command.env_remove(name);
    }
    command.stdin(slave.try_clone()?).stdout(slave.try_clone()?).stderr(slave);
    // SAFETY: setsid, ioctl and fcntl are async-signal-safe, and nothing
    // else runs here. Standard input is the slave by the time this closure
    // runs.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            // The program gets the pty and nothing else of the daemon's:
            // not a descriptor some library opened without CLOEXEC, nor the
            // other end of a pipe caught half made (D153).
            molf_platform::fds::cloexec_above_stderr();
            Ok(())
        });
    }
    let child = command.spawn()?;
    // The pid is all we keep: the reader waits for it itself, under the lock
    // `kill` signals under, which `Child::wait` would not know about. The
    // parent's copies of the slave go with `command`: kept open, they would
    // keep the reader from ever seeing the hangup.
    Ok(child.id() as libc::pid_t)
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

// The slave end is opened in a way of each system's own (`open_slave`), and
// only these two are written: another system is a port to make, not a build
// that happens to compile and then misbehaves.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
compile_error!("molf-session opens ptys on Linux and macOS only");

/// A new pty pair, both ends close-on-exec. Nothing but the child may hold
/// the slave: a copy inherited by any other process — a concurrent launch in
/// this daemon — keeps the terminal open after the program's exit, and the
/// reader never sees the hangup that ends the session.
fn open_terminal(size: Size) -> io::Result<(File, File)> {
    let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | MASTER_CLOEXEC) };
    if master < 0 {
        return Err(io::Error::last_os_error());
    }
    let master = unsafe { File::from_raw_fd(master) };
    #[cfg(not(target_os = "linux"))]
    set_cloexec(&master)?;
    if unsafe { libc::grantpt(master.as_raw_fd()) } < 0 || unsafe { libc::unlockpt(master.as_raw_fd()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let slave = open_slave(&master)?;
    if unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, &size.winsize()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((master, slave))
}

#[cfg(target_os = "linux")]
const MASTER_CLOEXEC: libc::c_int = libc::O_CLOEXEC;
// Darwin's posix_openpt rejects O_CLOEXEC; the flag is set right after, and a
// fork in between is the one window left.
#[cfg(not(target_os = "linux"))]
const MASTER_CLOEXEC: libc::c_int = 0;

#[cfg(not(target_os = "linux"))]
fn set_cloexec(file: &File) -> io::Result<()> {
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// TIOCGPTPEER opens the slave atomically with CLOEXEC, without a shared
/// ptsname buffer or a path lookup that could race with another mount.
#[cfg(target_os = "linux")]
fn open_slave(master: &File) -> io::Result<File> {
    let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    let slave = unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCGPTPEER, flags) };
    if slave < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(slave) })
}

/// By name, which Darwin hands out through TIOCPTYGNAME into a buffer of our
/// own rather than through `ptsname`'s static one.
#[cfg(target_os = "macos")]
fn open_slave(master: &File) -> io::Result<File> {
    let mut name = [0 as libc::c_char; 128];
    if unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCPTYGNAME as _, name.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let slave = unsafe { libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if slave < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(slave) })
}

/// The reader and the writer. Both hold the session's shared part; neither
/// holds the `Session`, whose drop is what kills the program.
fn spawn_threads(
    shared: &Arc<Shared>,
    writer_master: File,
    reader_master: File,
    (waker, wake_reader): (Waker, WakeReader),
    child: libc::pid_t,
) {
    let id = shared.id;
    let waker = Arc::new(waker);
    let writer = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-in-{}", id.0))
        .spawn(move || write_queued(&writer.input, writer_master))
        .expect("pty writer thread");

    // The program's exit is heard from the process, not only from the pty:
    // whatever it left behind holding the terminal — a server that called
    // `setsid`, a `nohup` job — keeps the pty open for as long as it lives,
    // and the session ends when its program does (DM10).
    let exited = waker.clone();
    std::thread::Builder::new()
        .name(format!("pty-wait-{}", id.0))
        .spawn(move || {
            if wait_for_exit(child) {
                exited.wake();
            }
        })
        .expect("pty wait thread");

    let reader = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-{}", id.0))
        .spawn(move || read_until_exit(&reader, reader_master, child, &waker, wake_reader))
        .expect("pty reader thread");
}

/// How long the reader goes on after the program's exit, for what it wrote
/// just before: the kernel moves a pty's output to the master side on a work
/// queue of its own, so the last bytes may be readable only a moment after
/// the exit. Without anything else holding the terminal the end of the pty
/// comes much sooner; this bounds the wait when something does.
const AFTER_EXIT: Duration = Duration::from_millis(200);

fn read_until_exit(shared: &Shared, mut master: File, child: libc::pid_t, waker: &Waker, mut exited: WakeReader) {
    let mut buf = vec![0u8; 65536];
    let mut deadline: Option<Instant> = None;
    loop {
        let timeout = deadline.map(|at| at.saturating_duration_since(Instant::now()));
        match exited.wait(master.as_raw_fd(), waker, timeout) {
            Ok(Ready::Socket) => {}
            Ok(Ready::Woken) => {
                deadline.get_or_insert_with(|| Instant::now() + AFTER_EXIT);
                continue;
            }
            // An interrupted wait reads as a timeout too: only a deadline
            // that has passed ends the loop.
            Ok(Ready::Timeout) if deadline.is_some_and(|at| Instant::now() >= at) => break,
            Ok(Ready::Timeout) => continue,
            Err(_) => break,
        }
        let n = match master.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            // EIO on the master means the slave side is closed: the program
            // exited, and with it — it leads the session — the kernel hung
            // the terminal up under what it left behind in its session.
            Err(_) => break,
        };
        // `MOLF_LOG=molf_session::pty=trace`; the head is built only then.
        tracing::trace!(target: "molf_session::pty", session = shared.id.0, bytes = n, head = ?String::from_utf8_lossy(&buf[..n.min(80)]), "read");
        shared.term.lock().unwrap().feed(&buf[..n]);
        shared.bytes.fetch_add(n as u64, Ordering::Relaxed);
        shared.last_output_ms.store(shared.started.elapsed().as_millis() as u64, Ordering::Relaxed);
        shared.deliver_reported();
        shared.emit(Event::Output);
    }
    shared.input.close();
    let exit = shared.reap(child);
    shared.emit(Event::Output);
    shared.emit(Event::Exited(exit));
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
