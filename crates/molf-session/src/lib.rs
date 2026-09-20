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
//! program to read (`input`); callers come in on their own threads and meet
//! the first two at the engine's mutex, held for one operation at a time.

use std::{
    ffi::CString,
    fs::File,
    io::Read,
    os::fd::{AsRawFd, FromRawFd},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

mod input;

pub use ghostty_vt::{
    CursorShape, Direction as SearchDirection, Frame, Pos, Rgb, Scroll, Scrollbar, SearchMatch as Match, Span,
    attrs,
};
use ghostty_vt::{Hooks, KeyEvent, Renderer, SearchAnchor, Term};
pub use input::{InputError, Key, KeyAction, MAX_QUEUED_INPUT_BYTES, Mouse, MouseButton, MouseKind, mods};
use input::{InputQueue, spawn_writer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u64);

/// What a session tells the world. `Output` is a signal, not the data: the
/// bytes are already in the engine by the time it fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Output,
    Title(String),
    /// Decoded from OSC 7 / OSC 9;9 / OSC 1337; `None` when the shell cleared it.
    Pwd(Option<PathBuf>),
    Bell,
    Notification { title: String, body: String },
    /// The program turned mouse reporting on or off: from here on the mouse
    /// belongs to it, or to the window again (T5, T19).
    Modes { mouse: bool },
    Exited(i32),
}

pub type Listener = Arc<dyn Fn(SessionId, Event) + Send + Sync>;

/// How to start a session.
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    pub scrollback: usize,
    /// Bytes the fresh engine is fed before the program starts, so the new
    /// program writes below a past: what [`Session::restart_prelude`] made of
    /// the session this one replaces (DM13, ST4). It is output, not state —
    /// whatever modes the old program left on are not in it.
    pub prelude: Option<Vec<u8>>,
    /// Default foreground and background, from the theme.
    pub colors: Option<(Rgb, Rgb)>,
    /// The sixteen ANSI colours, from the theme (T12).
    pub palette: Option<[Rgb; 16]>,
}

impl Launch {
    /// The user's shell, interactive because its stdin is a tty.
    pub fn shell(cwd: impl Into<PathBuf>) -> Self {
        Self {
            program: login_shell(),
            args: Vec::new(),
            cwd: cwd.into(),
            env: Vec::new(),
            cols: 80,
            rows: 24,
            scrollback: 10_000,
            prelude: None,
            colors: None,
            palette: None,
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
        libc::getpwuid_r(libc::getuid(), &mut passwd, buffer.as_mut_ptr() as *mut libc::c_char, buffer.len(), &mut result)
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
}

pub struct Session {
    pub id: SessionId,
    pub launch: Launch,
    pub started: Instant,
    term: Arc<Mutex<Term>>,
    /// Consumes the engine's dirty flags on update, so there is exactly one
    /// per terminal — it lives with the terminal, not with a view.
    renderer: Mutex<Renderer>,
    master: File,
    /// Everything bound for the pty goes through here; see `input`.
    input: Arc<InputQueue>,
    listener: Listener,
    child: libc::pid_t,
    size: Mutex<(u16, u16)>,
    meta: Arc<Mutex<Meta>>,
    /// Where a search stands, so that "next" has something to be next to.
    search: Mutex<Option<SearchState>>,
    exit: Arc<Mutex<Option<i32>>>,
    /// Milliseconds since `started`; an atomic so the reader thread never
    /// contends with the interface for it.
    last_output_ms: Arc<AtomicU64>,
    /// Set by `kill`: whoever kills a session no longer wants to hear from
    /// it, and the reader thread must not wake anyone on its way out. GPUI's
    /// test scheduler treats a wake-up from a foreign thread as a failure,
    /// and that is how this was found.
    silenced: Arc<AtomicBool>,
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

struct EngineHooks {
    id: SessionId,
    listener: Listener,
    input: Arc<InputQueue>,
    meta: Arc<Mutex<Meta>>,
}

impl Hooks for EngineHooks {
    fn write_pty(&self, bytes: &[u8]) {
        // This runs under the engine lock on the thread that reads the pty:
        // a blocking write here, to a program that is itself blocked writing
        // to us, is a deadlock with every other user of the lock in it. A
        // reply that does not fit in the queue is dropped; its program has
        // thirty-two megabytes of unread input and is not waiting for it.
        let _ = self.input.push(bytes.to_vec());
    }

    fn title_changed(&self, title: &str) {
        self.meta.lock().unwrap().title = title.to_string();
        (self.listener)(self.id, Event::Title(title.to_string()));
    }

    fn pwd_changed(&self, pwd: &str) {
        let path = decode_pwd(pwd);
        self.meta.lock().unwrap().pwd = path.clone();
        (self.listener)(self.id, Event::Pwd(path));
    }

    fn bell(&self) {
        (self.listener)(self.id, Event::Bell);
    }

    fn notification(&self, title: &str, body: &str) {
        (self.listener)(
            self.id,
            Event::Notification { title: title.to_string(), body: body.to_string() },
        );
    }
}

/// OSC 7 carries a URI, OSC 9;9 and OSC 1337 a bare path. The URI is
/// `file://host/path` from most shell integrations and
/// `kitty-shell-cwd://host/path` from kitty's, which chose its own scheme so
/// that terminals mishandling `file://` hosts would ignore it. Any
/// `scheme://host/path` is read the same way; the host is dropped: a
/// directory on another machine is not one we can open, and every
/// integration in the wild sends the local hostname.
pub fn decode_pwd(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    let path = match raw.split_once("://") {
        Some((scheme, rest)) if !scheme.is_empty() && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) => {
            let slash = rest.find('/')?;
            percent_decode(&rest[slash..])
        }
        _ => raw.to_string(),
    };
    Some(PathBuf::from(path))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Session {
    pub fn spawn(id: SessionId, launch: Launch, listener: Listener) -> std::io::Result<Self> {
        let (cols, rows) = (launch.cols.max(2), launch.rows.max(1));
        let mut term = Term::new(cols, rows, launch.scrollback);
        if let Some((fg, bg)) = launch.colors {
            term.set_default_colors(fg, bg);
        }
        if let Some(palette) = launch.palette {
            term.set_palette(palette);
        }
        term.resize(cols, rows);
        // Before the hooks exist and before the program does: the past makes
        // no events and gets no replies.
        if let Some(prelude) = &launch.prelude {
            term.feed(prelude);
        }

        let mut master_fd: libc::c_int = -1;
        let mut size = winsize(cols, rows);
        let program = CString::new(launch.program.as_str())?;
        let mut argv: Vec<CString> = vec![program.clone()];
        for arg in &launch.args {
            argv.push(CString::new(arg.as_str())?);
        }
        let mut env: Vec<(CString, CString)> = Vec::new();
        for (key, value) in default_env(id).iter().chain(launch.env.iter()) {
            env.push((CString::new(key.as_str())?, CString::new(value.as_str())?));
        }
        let cwd = CString::new(launch.cwd.to_string_lossy().as_bytes())?;

        let pid = unsafe { fork_terminal(&mut master_fd, &mut size) };
        if pid < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if pid == 0 {
            // Child. Only what is safe after fork in a threaded process.
            unsafe {
                libc::chdir(cwd.as_ptr());
                for (key, value) in &env {
                    libc::setenv(key.as_ptr(), value.as_ptr(), 1);
                }
                let mut ptrs: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
                ptrs.push(std::ptr::null());
                libc::execvp(program.as_ptr(), ptrs.as_ptr());
                libc::_exit(127);
            }
        }

        let master = unsafe { File::from_raw_fd(master_fd) };
        let meta = Arc::new(Mutex::new(Meta::default()));
        let input = Arc::new(InputQueue::default());
        spawn_writer(format!("pty-in-{}", id.0), master.try_clone()?, input.clone());
        term.set_hooks(Box::new(EngineHooks {
            id,
            listener: listener.clone(),
            input: input.clone(),
            meta: meta.clone(),
        }));
        let term = Arc::new(Mutex::new(term));

        let started = Instant::now();
        let exit = Arc::new(Mutex::new(None));
        let last_output_ms = Arc::new(AtomicU64::new(0));
        let silenced = Arc::new(AtomicBool::new(false));
        spawn_reader(Reader {
            id,
            master: master.try_clone()?,
            child: pid,
            term: term.clone(),
            meta: meta.clone(),
            input: input.clone(),
            exit: exit.clone(),
            last_output_ms: last_output_ms.clone(),
            started,
            listener: listener.clone(),
            silenced: silenced.clone(),
        });

        Ok(Self {
            id,
            launch,
            started,
            term,
            renderer: Mutex::new(Renderer::new()),
            master,
            input,
            listener,
            child: pid,
            size: Mutex::new((cols, rows)),
            meta,
            search: Mutex::new(None),
            exit,
            last_output_ms,
            silenced,
        })
    }

    /// Bytes for the program exactly as given, for a caller that has already
    /// decided what they are. Like every way in, it queues and returns.
    pub fn write(&self, bytes: &[u8]) -> Result<(), InputError> {
        self.input.push(bytes.to_vec())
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
            let mut term = self.term.lock().unwrap();
            let bytes = encode(&mut term);
            self.input.push(bytes)?;
            let away = follow && !term.scrollbar().at_bottom();
            if away {
                term.scroll(Scroll::Bottom);
            }
            away
        };
        // The picture changed although the program printed nothing, and the
        // caller, who only pressed a key, has no reason to suspect it.
        if moved && !self.silenced.load(Ordering::SeqCst) {
            (self.listener)(self.id, Event::Output);
        }
        Ok(())
    }

    /// Bytes accepted and not yet taken by the pty.
    pub fn queued_input_bytes(&self) -> usize {
        self.input.queued_bytes()
    }

    /// True while the program has a mouse mode on. Changes arrive as
    /// [`Event::Modes`].
    pub fn mouse_reporting(&self) -> bool {
        self.term.lock().unwrap().mouse_reporting()
    }

    /// The current screen, from the engine's render state. The terminal lock
    /// is held for the update only; the walk over cells happens after it.
    pub fn frame(&self) -> Frame {
        self.frame_snapshot().0
    }

    /// The row address space must describe the exact cells being published.
    /// Reading it after releasing the terminal lock races resize and eviction.
    pub fn frame_snapshot(&self) -> (Frame, Scrollbar, u64) {
        let mut renderer = self.renderer.lock().unwrap();
        let (scrollbar, revision) = {
            let term = self.term.lock().unwrap();
            renderer.update(&term);
            (term.scrollbar(), term.history_revision())
        };
        (renderer.frame(), scrollbar, revision)
    }

    /// Both halves of a resize: the grid reflows, the program is told (W2).
    pub fn resize(&self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        let mut size = self.size.lock().unwrap();
        if *size == (cols, rows) {
            return;
        }
        *size = (cols, rows);
        self.term.lock().unwrap().resize(cols, rows);
        let ws = winsize(cols, rows);
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
    }

    pub fn size(&self) -> (u16, u16) {
        *self.size.lock().unwrap()
    }

    /// What this session shows, as bytes for the [`Launch::prelude`] of the
    /// one that replaces it: history and the primary screen with their
    /// colours, then a dim rule across the width. No words in the rule — the
    /// daemon has no language (L3) — and no state in the bytes: not the
    /// alternate screen, not the mouse, bracketed paste or keyboard modes,
    /// not half of an escape sequence. The engine writes content as text and
    /// SGR only, so a new engine fed this inherits a picture and nothing else.
    ///
    /// For a session whose program is gone — exited, or killed and reaped. It
    /// takes the engine off the alternate screen to reach the primary one,
    /// which a live full-screen program would not survive gracefully; and a
    /// program still printing would go on printing past the snapshot.
    ///
    /// Hyperlinks are lost: the engine's VT formatter does not write OSC 8.
    pub fn restart_prelude(&self) -> Vec<u8> {
        let mut term = self.term.lock().unwrap();
        let (cols, _) = term.size();
        let mut out = term.dump_content_vt();
        if !out.is_empty() {
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"\x1b[0;2m");
        out.extend_from_slice("─".repeat(cols as usize).as_bytes());
        out.extend_from_slice(b"\x1b[0m\r\n");
        out
    }

    /// Case-insensitive search through history and screen. The same query
    /// again moves on to the next match in `direction`; a changed query
    /// starts from the match it stands on, so typing a longer word does not
    /// jump while it still fits; a first query starts from what is visible.
    /// A hit moves the viewport to show it and comes back in viewport
    /// coordinates. As with [`scroll`](Self::scroll), asking for a new frame
    /// afterwards is the caller's part.
    pub fn search(&self, query: &str, direction: SearchDirection) -> Option<Match> {
        let mut term = self.term.lock().unwrap();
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
        self.term.lock().unwrap().scroll(Scroll::Bottom);
    }

    /// Text between two cells, both inclusive, by absolute row — the row
    /// space of [`Scrollbar`]. Soft-wrapped rows come back as one line and
    /// trailing blanks are dropped (T6). `None` when the range is outside
    /// what the terminal holds.
    ///
    /// Row numbers age; [`read_text_at`](Self::read_text_at) is the form that
    /// notices.
    pub fn read_text(&self, start: impl Into<Pos>, end: impl Into<Pos>) -> Option<String> {
        self.term.lock().unwrap().read_text(start.into(), end.into())
    }

    /// [`read_text`](Self::read_text) for rows addressed at a known
    /// [`history_revision`](Self::history_revision). The check and the read
    /// are one step under the engine lock: comparing first and reading after
    /// leaves a gap in which a busy program evicts a page, and the person
    /// copies text they never selected.
    pub fn read_text_at(
        &self,
        revision: u64,
        start: impl Into<Pos>,
        end: impl Into<Pos>,
    ) -> Result<String, ReadError> {
        let term = self.term.lock().unwrap();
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
        self.term.lock().unwrap().history_revision()
    }

    /// Drop the history above the screen. The caller asks for a new frame.
    pub fn clear_scrollback(&self) {
        self.term.lock().unwrap().clear_scrollback();
    }

    /// Moves the viewport through history. The engine holds the position
    /// because the engine holds the history; a client's copy of the picture
    /// has nothing to scroll through, which is why this is a call and not a
    /// local act.
    /// The caller is responsible for asking for a new frame afterwards: the
    /// picture changed although the program printed nothing, and nothing here
    /// knows who is watching.
    pub fn scroll(&self, scroll: Scroll) {
        self.term.lock().unwrap().scroll(scroll);
    }

    pub fn scrollbar(&self) -> Scrollbar {
        self.term.lock().unwrap().scrollbar()
    }

    /// True when OSC 133 marks say the cursor sits at a shell prompt.
    pub fn at_prompt(&self) -> bool {
        self.term.lock().unwrap().cursor_at_prompt()
    }

    /// The theme changed under a running program.
    pub fn set_colors(&self, fg: Rgb, bg: Rgb) {
        self.term.lock().unwrap().set_default_colors(fg, bg);
    }

    /// The sixteen ANSI colours of the theme (T12).
    pub fn set_palette(&self, palette: [Rgb; 16]) {
        self.term.lock().unwrap().set_palette(palette);
    }

    pub fn meta(&self) -> Meta {
        self.meta.lock().unwrap().clone()
    }

    pub fn exit_code(&self) -> Option<i32> {
        *self.exit.lock().unwrap()
    }

    pub fn is_alive(&self) -> bool {
        self.exit_code().is_none()
    }

    pub fn idle_for(&self) -> Duration {
        let last = Duration::from_millis(self.last_output_ms.load(Ordering::Relaxed));
        self.started.elapsed().saturating_sub(last)
    }

    /// Resolve the foreground group through the platform, so changing a shell's
    /// directory does not depend on that shell emitting OSC 7.
    pub fn foreground(&self) -> Option<Foreground> {
        let pgid = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        if pgid <= 0 {
            return None;
        }
        foreground_process(pgid)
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
        self.launch.cwd.clone()
    }

    /// End the program and stop listening to it: no event follows a kill.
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
        self.silenced.store(true, Ordering::SeqCst);
        self.input.close();
        // Held across the signals: the reader reaps the child under this
        // lock, so while it says "not exited" the pid is still the child's,
        // at worst a zombie, and cannot have become somebody else's.
        let exit = self.exit.lock().unwrap();
        if exit.is_some() {
            return;
        }
        // `forkpty` made the child a session leader, so its pid names its
        // group as well.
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
        if self.is_alive() {
            self.kill();
        }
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
    Some(Foreground { pid, comm: comm.trim().to_string(), cwd })
}

#[cfg(target_os = "macos")]
fn foreground_process(pid: libc::pid_t) -> Option<Foreground> {
    use std::{ffi::CStr, os::unix::ffi::OsStrExt};
    let mut name = [0u8; 1024];
    let count = unsafe { libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) };
    if count <= 0 { return None; }
    let comm = CStr::from_bytes_until_nul(&name).ok()?.to_string_lossy().into_owned();
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of_val(&info) as i32;
    let count = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, (&mut info as *mut libc::proc_vnodepathinfo).cast(), size) };
    let cwd = if count == size {
        // The kernel ABI uses a fixed NUL-terminated byte path; non-UTF-8 names
        // must stay bytes until the UI boundary.
        let bytes = unsafe { std::slice::from_raw_parts(info.pvi_cdir.vip_path.as_ptr().cast::<u8>(), 1024) };
        CStr::from_bytes_until_nul(bytes).ok().map(|p| PathBuf::from(std::ffi::OsStr::from_bytes(p.to_bytes())))
    } else { None };
    Some(Foreground { pid, comm, cwd })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn foreground_process(_: libc::pid_t) -> Option<Foreground> { None }

// forkpty opens the slave without CLOEXEC. Concurrent process launches can
// inherit it and prevent the reader from ever observing the shell's hangup.
#[cfg(target_os = "linux")]
fn open_terminal(size: &libc::winsize) -> std::io::Result<(File, File)> {
    let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if master < 0 { return Err(std::io::Error::last_os_error()); }
    let master = unsafe { File::from_raw_fd(master) };
    if unsafe { libc::grantpt(master.as_raw_fd()) } < 0
        || unsafe { libc::unlockpt(master.as_raw_fd()) } < 0
    {
        return Err(std::io::Error::last_os_error());
    }
    // TIOCGPTPEER opens the slave atomically with CLOEXEC, without a shared
    // ptsname buffer or a path lookup that could race with another mount.
    let slave = unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCGPTPEER, libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if slave < 0 { return Err(std::io::Error::last_os_error()); }
    let slave = unsafe { File::from_raw_fd(slave) };
    if unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, size) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((master, slave))
}

#[cfg(target_os = "linux")]
unsafe fn fork_terminal(master_fd: &mut libc::c_int, size: &mut libc::winsize) -> libc::pid_t {
    use std::os::fd::IntoRawFd;
    let (master, slave) = match open_terminal(size) {
        Ok(pair) => pair,
        Err(_) => return -1,
    };
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe {
            libc::close(master.into_raw_fd());
            if libc::login_tty(slave.into_raw_fd()) < 0 { libc::_exit(127); }
        }
    } else if pid > 0 {
        *master_fd = master.into_raw_fd();
    }
    pid
}

#[cfg(not(target_os = "linux"))]
unsafe fn fork_terminal(master_fd: &mut libc::c_int, size: &mut libc::winsize) -> libc::pid_t {
    unsafe { libc::forkpty(master_fd, std::ptr::null_mut(), std::ptr::null_mut(), size) }
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: cols * 8, ws_ypixel: rows * 16 }
}

struct Reader {
    id: SessionId,
    master: File,
    child: libc::pid_t,
    term: Arc<Mutex<Term>>,
    meta: Arc<Mutex<Meta>>,
    input: Arc<InputQueue>,
    exit: Arc<Mutex<Option<i32>>>,
    last_output_ms: Arc<AtomicU64>,
    started: Instant,
    listener: Listener,
    silenced: Arc<AtomicBool>,
}

fn spawn_reader(reader: Reader) {
    let Reader { id, mut master, child, term, meta, input, exit, last_output_ms, started, listener, silenced } = reader;
    std::thread::Builder::new()
        .name(format!("pty-{}", id.0))
        .spawn(move || {
            let mut buf = vec![0u8; 65536];
            let quiet = || silenced.load(Ordering::SeqCst);
            let mut mouse = false;
            loop {
                match master.read(&mut buf) {
                    // EIO on the master means the slave side is closed: the
                    // program exited, and with it — it leads the session —
                    // the kernel hung the terminal up under anything it left
                    // behind holding it.
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if std::env::var_os("MOLF_TRACE_PTY").is_some() {
                            eprintln!("pty-{}: {} bytes: {:?}", id.0, n, String::from_utf8_lossy(&buf[..n.min(80)]));
                        }
                        let mouse_now = {
                            let mut term = term.lock().unwrap();
                            term.feed(&buf[..n]);
                            term.mouse_reporting()
                        };
                        meta.lock().unwrap().bytes += n as u64;
                        last_output_ms
                            .store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                        if !quiet() {
                            // The engine has no callback for a mode change, so
                            // the one mode the window acts on is compared
                            // after every read.
                            if mouse_now != mouse {
                                listener(id, Event::Modes { mouse: mouse_now });
                            }
                            listener(id, Event::Output);
                        }
                        mouse = mouse_now;
                    }
                }
            }
            input.close();

            // Wait without reaping, then reap under the lock `kill` signals
            // under: between a reap and the note of it, the pid is free for
            // the system to hand to a stranger.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            unsafe { libc::waitid(libc::P_PID, child as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
            let code = {
                let mut exit = exit.lock().unwrap();
                let mut status: libc::c_int = 0;
                let code = if unsafe { libc::waitpid(child, &mut status, 0) } == child {
                    if libc::WIFEXITED(status) {
                        libc::WEXITSTATUS(status)
                    } else if libc::WIFSIGNALED(status) {
                        128 + libc::WTERMSIG(status)
                    } else {
                        -1
                    }
                } else {
                    -1
                };
                *exit = Some(code);
                code
            };
            if !quiet() {
                listener(id, Event::Output);
                listener(id, Event::Exited(code));
            }
        })
        .expect("pty reader thread");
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
