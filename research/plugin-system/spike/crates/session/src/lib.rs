//! Sessions: a pty, an engine and the events they produce, with no window in
//! sight.
//!
//! This is the seam the assembly exists to test. A session belongs to the
//! application, never to a window: a tab shows one, a window lists tabs, and
//! moving a tab is moving a reference. Everything that crosses this boundary —
//! bytes in, frames and events out, size, snapshot — is what a daemon would
//! have to carry one day, which is why the crate knows nothing about GPUI.

use std::{
    ffi::CString,
    fs::File,
    io::{Read, Write},
    os::fd::{AsRawFd, FromRawFd},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub use ghostty_vt::{Frame, Rgb, Scroll, Scrollbar, Span};
use ghostty_vt::{Hooks, Renderer, Term};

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
    /// An engine snapshot to decode before the program starts: the screen and
    /// history come back, and the new program writes into a past.
    pub restore: Option<Vec<u8>>,
    /// Default foreground and background, from the theme.
    pub colors: Option<(Rgb, Rgb)>,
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
            restore: None,
            colors: None,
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
    child: libc::pid_t,
    size: Mutex<(u16, u16)>,
    meta: Arc<Mutex<Meta>>,
    exit: Arc<Mutex<Option<i32>>>,
    /// Milliseconds since `started`; an atomic so the reader thread never
    /// contends with the interface for it.
    last_output_ms: Arc<AtomicU64>,
    /// Set by `kill`: whoever kills a session no longer wants to hear from
    /// it, and the reader thread must not wake anyone on its way out. GPUI's
    /// test scheduler treats a wake-up from a foreign thread as a failure,
    /// and that is how this was found.
    silenced: Arc<std::sync::atomic::AtomicBool>,
}

struct EngineHooks {
    id: SessionId,
    listener: Listener,
    master: File,
    meta: Arc<Mutex<Meta>>,
}

impl Hooks for EngineHooks {
    fn write_pty(&self, bytes: &[u8]) {
        let _ = (&self.master).write_all(bytes);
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
        let mut term = match &launch.restore {
            Some(bytes) => Term::restore(bytes),
            None => Term::new(cols, rows, launch.scrollback),
        };
        // Before any input: a snapshot taken mid-sequence is refused unless the
        // engine was told to keep the parser's tail in advance (D13).
        term.track_continuation(4096);
        if let Some((fg, bg)) = launch.colors {
            term.set_default_colors(fg, bg);
        }
        term.resize(cols, rows);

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

        let pid = unsafe {
            libc::forkpty(&mut master_fd, std::ptr::null_mut(), std::ptr::null_mut(), &mut size)
        };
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
        term.set_hooks(Box::new(EngineHooks {
            id,
            listener: listener.clone(),
            master: master.try_clone()?,
            meta: meta.clone(),
        }));
        let term = Arc::new(Mutex::new(term));

        let started = Instant::now();
        let exit = Arc::new(Mutex::new(None));
        let last_output_ms = Arc::new(AtomicU64::new(0));
        let silenced = Arc::new(std::sync::atomic::AtomicBool::new(false));
        spawn_reader(
            id,
            master.try_clone()?,
            pid,
            term.clone(),
            meta.clone(),
            exit.clone(),
            last_output_ms.clone(),
            started,
            listener,
            silenced.clone(),
        );

        Ok(Self {
            id,
            launch,
            started,
            term,
            renderer: Mutex::new(Renderer::new()),
            master,
            child: pid,
            size: Mutex::new((cols, rows)),
            meta,
            exit,
            last_output_ms,
            silenced,
        })
    }

    /// Bytes from the keyboard. `&self` because `File` writes through a shared
    /// reference, so the interface never needs the session mutably for typing.
    pub fn write(&self, bytes: &[u8]) {
        let _ = (&self.master).write_all(bytes);
    }

    /// The current screen, from the engine's render state. The terminal lock
    /// is held for the update only; the walk over cells happens after it.
    pub fn frame(&self) -> Frame {
        let mut renderer = self.renderer.lock().unwrap();
        {
            let term = self.term.lock().unwrap();
            renderer.update(&term);
        }
        renderer.frame()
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

    /// The whole terminal — both screens, modes, history, the parser's tail —
    /// as bytes a later `Launch::restore` brings back.
    pub fn snapshot(&self) -> Vec<u8> {
        self.term.lock().unwrap().snapshot()
    }

    /// True when OSC 133 marks say the cursor sits at a shell prompt.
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

    pub fn at_prompt(&self) -> bool {
        self.term.lock().unwrap().cursor_at_prompt()
    }

    /// The theme changed under a running program.
    pub fn set_colors(&self, fg: Rgb, bg: Rgb) {
        self.term.lock().unwrap().set_default_colors(fg, bg);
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
    pub fn kill(&self) {
        self.silenced.store(true, Ordering::SeqCst);
        unsafe { libc::kill(self.child, libc::SIGHUP) };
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

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: cols * 8, ws_ypixel: rows * 16 }
}

#[allow(clippy::too_many_arguments)]
fn spawn_reader(
    id: SessionId,
    mut reader: File,
    child: libc::pid_t,
    term: Arc<Mutex<Term>>,
    meta: Arc<Mutex<Meta>>,
    exit: Arc<Mutex<Option<i32>>>,
    last_output_ms: Arc<AtomicU64>,
    started: Instant,
    listener: Listener,
    silenced: Arc<std::sync::atomic::AtomicBool>,
) {
    std::thread::Builder::new()
        .name(format!("pty-{}", id.0))
        .spawn(move || {
            let mut buf = vec![0u8; 65536];
            let quiet = || silenced.load(Ordering::SeqCst);
            loop {
                match reader.read(&mut buf) {
                    // EIO on the master means the child closed the slave.
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if std::env::var_os("MOLF_TRACE_PTY").is_some() {
                            eprintln!("pty-{}: {} bytes: {:?}", id.0, n, String::from_utf8_lossy(&buf[..n.min(80)]));
                        }
                        term.lock().unwrap().feed(&buf[..n]);
                        meta.lock().unwrap().bytes += n as u64;
                        last_output_ms
                            .store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                        if !quiet() {
                            listener(id, Event::Output);
                        }
                    }
                }
            }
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
            *exit.lock().unwrap() = Some(code);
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
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::mpsc;

    fn launch(script: &str) -> Launch {
        let mut launch = Launch::shell("/tmp");
        launch.program = "/bin/sh".to_string();
        launch.args = vec!["-c".to_string(), script.to_string()];
        launch
    }

    fn run(script: &str) -> (Session, Vec<Event>) {
        let (tx, rx) = mpsc::channel();
        let listener: Listener = Arc::new(move |_, event| {
            let _ = tx.send(event);
        });
        let session = Session::spawn(SessionId(1), launch(script), listener).expect("spawn");
        let mut events = Vec::new();
        for event in rx.iter() {
            let done = matches!(event, Event::Exited(_));
            events.push(event);
            if done {
                break;
            }
        }
        (session, events)
    }

    #[test]
    fn output_title_pwd_and_exit_arrive_as_events() {
        let (session, events) = run(
            "printf 'hi there\\n'; printf '\\033]0;hello\\007'; printf '\\033]7;file://localhost/tmp/x%%20y\\007'; exit 3",
        );
        assert!(events.contains(&Event::Title("hello".into())), "{events:?}");
        assert!(events.contains(&Event::Pwd(Some(PathBuf::from("/tmp/x y")))), "{events:?}");
        assert_eq!(events.last(), Some(&Event::Exited(3)));
        assert!(frame_text(&session.frame()).contains("hi there"));
        assert_eq!(session.meta().title, "hello");
        assert_eq!(session.cwd(), PathBuf::from("/tmp/x y"));
    }

    #[test]
    fn a_snapshot_brings_the_screen_back_into_a_new_session() {
        let (first, _) = run("printf 'marker-42\\n'; exit 0");
        let bytes = first.snapshot();
        assert!(!bytes.is_empty());

        let (tx, rx) = mpsc::channel();
        let listener: Listener = Arc::new(move |_, event| {
            let _ = tx.send(event);
        });
        let mut second = launch("printf 'after\\n'; exit 0");
        second.restore = Some(bytes);
        let session = Session::spawn(SessionId(2), second, listener).expect("spawn");
        for event in rx.iter() {
            if matches!(event, Event::Exited(_)) {
                break;
            }
        }
        let text = frame_text(&session.frame());
        assert!(text.contains("marker-42"), "{text}");
        assert!(text.contains("after"), "{text}");
    }

    #[test]
    fn the_foreground_process_is_visible_from_the_kernel() {
        let (tx, rx) = mpsc::channel();
        let listener: Listener = Arc::new(move |_, event| {
            let _ = tx.send(event);
        });
        // Darwin's /bin/sh retains its process for the last command. Replace it
        // explicitly so the foreground group leader is the program under test.
        let session =
            Session::spawn(SessionId(3), launch("cd /tmp && exec sleep 0.5"), listener).expect("spawn");
        std::thread::sleep(Duration::from_millis(150));
        let foreground = session.foreground().expect("a foreground process");
        assert_eq!(foreground.comm, "sleep");
        assert_eq!(foreground.cwd, Some(Path::new("/tmp").canonicalize().unwrap()));
        for event in rx.iter() {
            if matches!(event, Event::Exited(_)) {
                break;
            }
        }
    }

    #[test]
    fn pwd_uris_decode() {
        assert_eq!(decode_pwd(""), None);
        assert_eq!(decode_pwd("file://host/a/b"), Some(PathBuf::from("/a/b")));
        assert_eq!(decode_pwd("file:///a/b"), Some(PathBuf::from("/a/b")));
        assert_eq!(decode_pwd("/plain"), Some(PathBuf::from("/plain")));
        assert_eq!(decode_pwd("file://h/a%20b/%C3%A9"), Some(PathBuf::from("/a b/é")));
        assert_eq!(decode_pwd("kitty-shell-cwd://desktop/home/v/work/uprj"), Some(PathBuf::from("/home/v/work/uprj")));
        assert_eq!(decode_pwd("kitty-shell-cwd://desktop"), None, "no path after the host");
    }
}

#[cfg(test)]
mod silence {
    use super::*;
    use std::sync::mpsc;

    /// What the workspace tests rely on: a program that prints nothing sends
    /// nothing until it is killed. If this fails, the pty thread is waking
    /// the interface for a reason worth knowing.
    #[test]
    fn a_silent_program_sends_no_events_until_killed() {
        let (tx, rx) = mpsc::channel();
        let listener: Listener = Arc::new(move |_, event| {
            let _ = tx.send(event);
        });
        let mut launch = Launch::shell("/tmp");
        launch.program = "cat".to_string();
        let session = Session::spawn(SessionId(9), launch, listener).expect("spawn");
        std::thread::sleep(Duration::from_millis(400));
        let early: Vec<Event> = rx.try_iter().collect();
        assert!(early.is_empty(), "events before anything happened: {early:?}");
        session.kill();
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err(), "nothing after a kill");
        std::thread::sleep(Duration::from_millis(100));
        assert!(!session.is_alive());
    }
}

#[cfg(test)]
mod scroll_tests {
    use super::*;

    /// The viewport moves and the visible rows change with it. Written after
    /// the daemon died the first time this was called from a real window: a
    /// wrong struct across the FFI does not panic, it takes the process.
    #[test]
    fn the_viewport_moves_through_history() {
        let dir = std::env::temp_dir();
        let mut launch = Launch::shell(dir);
        launch.program = "/bin/sh".into();
        launch.args = vec!["-c".into(), "seq 1 200".into()];
        launch.rows = 10;
        launch.cols = 40;
        let session =
            Session::spawn(SessionId(1), launch, Arc::new(|_, _| {})).expect("spawn");
        std::thread::sleep(Duration::from_millis(700));

        let bottom = frame_text(&session.frame());
        let bar = session.scrollbar();
        assert!(bar.total > 10, "history should be deeper than the screen: {bar:?}");
        assert!(bar.at_bottom(), "a fresh session sits at the bottom");

        session.scroll(Scroll::By(-20));
        let scrolled = frame_text(&session.frame());
        assert_ne!(bottom, scrolled, "the screen must change when the viewport moves");
        assert!(!session.scrollbar().at_bottom());

        session.scroll(Scroll::Top);
        assert_eq!(session.scrollbar().offset, 0);

        // The row space of a scrollbar's offset and the row space of an
        // absolute scroll are the same one, which is what makes dragging a
        // thumb land where the thumb was let go.
        session.scroll(Scroll::Row(50));
        assert_eq!(session.scrollbar().offset, 50);

        session.scroll(Scroll::Bottom);
        assert!(session.scrollbar().at_bottom());
        assert_eq!(frame_text(&session.frame()), bottom, "back where it started");
        session.kill();
    }
}
