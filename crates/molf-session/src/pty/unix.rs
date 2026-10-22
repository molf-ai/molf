//! The terminal under a session on Linux and macOS: a pty owned by the
//! session's holder (`molf-hold`), which outlives this daemon
//! (docs/plan/holders.md).
//!
//! The holder passes the pty's master over its socket; the daemon writes the
//! program's input to it and sets its size itself, and reads the program's
//! output from the holder — which keeps whatever the daemon's last snapshot
//! does not cover, for the next daemon. There is one way to a holder, its
//! socket, and a session started a moment ago goes the same way as one
//! adopted after a restart.

use std::{
    fs::File,
    io,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use molf_hold::client::{self, Control, Held, Message, Next, Reader};

use super::default_env;
use crate::{Event, Exit, Foreground, Kept, Launch, PtyId, Shared, Size, input::write_queued, process::foreground_process};

/// A snapshot after this much output (holders.md, «Снимки»): what a new
/// daemon replays on top of the last one stays short.
const CHECKPOINT_EVERY: u64 = 1 << 20;
/// …and after this long without any, so a quiet screen is kept as it is.
const CHECKPOINT_IDLE: Duration = Duration::from_secs(2);

/// Where holders live and how they are started: given by the daemon, which
/// knows its runtime directory and its own files.
#[derive(Debug, Clone)]
pub struct HoldPlace {
    /// The `molf-hold` program.
    pub exe: PathBuf,
    /// `runtime/h`, where every holder's socket is.
    pub dir: PathBuf,
    /// `hold.log`, for every holder's standard error; `None` drops it.
    pub log: Option<PathBuf>,
}

impl Default for HoldPlace {
    /// Beside this program, sockets in the system's temporary directory:
    /// what a test that names nothing gets.
    fn default() -> Self {
        let dir = std::env::temp_dir().join(format!("molf-hold-{}", unsafe { libc::getuid() }));
        Self { exe: find_holder().unwrap_or_else(|| PathBuf::from("molf-hold")), dir, log: None }
    }
}

/// `molf-hold` beside the running program, or one folder up — where cargo
/// puts a binary for the tests in `deps/`. `MOLF_HOLD` names another.
pub fn find_holder() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("MOLF_HOLD") {
        return Some(PathBuf::from(path));
    }
    let exe = std::env::current_exe().ok()?;
    let here = exe.parent()?;
    [Some(here), here.parent()].into_iter().flatten().map(|dir| dir.join("molf-hold")).find(|path| path.is_file())
}

/// What a session's threads and its handle share of the holder.
struct Hold {
    control: Control,
    /// Bytes of output at the last checkpoint, in the holder's numbering.
    checkpointed: AtomicU64,
    /// Let go on purpose: a drop must not end the program (a restart).
    abandoned: AtomicBool,
}

/// The pty's master and the program on it, as the session keeps them.
pub(crate) struct Terminal {
    master: File,
    child: libc::pid_t,
    hold: Arc<Hold>,
}

/// What the threads take.
pub(crate) struct Ends {
    writer: File,
    reader: Reader,
    hold: Arc<Hold>,
    /// The program ended before this daemon came: its status.
    exited: Option<i32>,
}

/// A holder connected to and not yet a session: what the daemon checks
/// before taking it (holders.md, «Подхват при старте»).
pub struct Pending {
    held: Held,
}

impl Pending {
    pub fn id(&self) -> u64 {
        self.held.hello.id
    }

    /// The program's pid, which its holder reaps.
    pub fn child(&self) -> i32 {
        self.held.hello.child
    }

    /// What the daemon before left about the session; empty if nothing.
    pub fn note(&self) -> &[u8] {
        &self.held.note
    }

    /// How the program ended, if it did while no daemon listened.
    pub fn exit(&self) -> Option<Exit> {
        self.held.hello.exit.map(exit_of)
    }

    /// Not taken: the program is ended and the holder goes.
    pub fn hang_up(self) {
        let _ = self.held.control.hang_up();
    }

    /// Not taken, because the program has already ended: the holder goes.
    pub fn release(self) {
        let _ = self.held.control.release();
    }
}

impl Terminal {
    /// A holder of `size` with the program on it. An error means there is no
    /// program; the holder's own failure to start it comes back here.
    pub(crate) fn spawn(id: PtyId, launch: &Launch, size: Size) -> io::Result<(Self, Ends, Kept)> {
        let place = &launch.hold;
        let spawn = client::Spawn {
            dir: &place.dir,
            id: id.0,
            cols: size.cols,
            rows: size.rows,
            login: false,
            program: &launch.program,
            args: &launch.args,
        };
        let mut command = client::command(&place.exe, &spawn);
        command
            .current_dir(&launch.cwd)
            .envs(default_env(id))
            .envs(launch.env.iter().map(|(key, value)| (key, value)));
        for name in &launch.unset {
            command.env_remove(name);
        }
        let log = place.log.as_deref().and_then(open_log);
        Self::from_held(client::start(command, &place.dir, id.0, log)?)
    }

    /// Connects to the holder at `socket` — after a restart, or after a
    /// crash. Nothing is taken until [`Terminal::adopt`].
    pub(crate) fn connect(socket: &Path) -> io::Result<Pending> {
        Ok(Pending { held: client::connect(socket)? })
    }

    pub(crate) fn adopt(pending: Pending) -> io::Result<(Self, Ends, Kept)> {
        Self::from_held(pending.held)
    }

    fn from_held(held: Held) -> io::Result<(Self, Ends, Kept)> {
        let Held { hello, master, snapshot, note: _, tail, reader, control } = held;
        // No session without a writer, and no holder left without its
        // session: it would live on unseen.
        let writer = master.try_clone().inspect_err(|_| {
            let _ = control.hang_up();
        })?;
        let hold = Arc::new(Hold {
            control,
            checkpointed: AtomicU64::new(if snapshot.is_empty() { 0 } else { hello.base }),
            abandoned: AtomicBool::new(false),
        });
        let kept = Kept { snapshot, tail, base: hello.base };
        Ok((
            Self { master, child: hello.child, hold: hold.clone() },
            Ends { writer, reader, hold, exited: hello.exit },
            kept,
        ))
    }

    /// The program's pid.
    pub(crate) fn child_id(&self) -> u32 {
        self.child as u32
    }

    pub(crate) fn resize(&self, size: Size) {
        let ws = winsize(size);
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
    }

    /// The foreground process group, from the kernel. A group whose
    /// process cannot be read — another user's, under `sudo`, or one whose
    /// leader left while the group lives — is still something in front,
    /// with no name: taken for nothing, Stop would end it unasked (D302).
    pub(crate) fn foreground(&self) -> Option<Foreground> {
        let pgid = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        if pgid <= 0 {
            return None;
        }
        let unread = || Foreground { pid: pgid, comm: String::new(), cwd: None, leader: false };
        Some(Foreground { leader: pgid == self.child, ..foreground_process(pgid).unwrap_or_else(unread) })
    }

    /// The holder hangs the terminal up the way the kernel would (see
    /// `Session::kill`): only it reaps the program, so only it can be sure
    /// the pid is still the program's.
    pub(crate) fn hang_up(&self) {
        if !self.hold.abandoned.load(Ordering::SeqCst) {
            let _ = self.hold.control.hang_up();
        }
    }

    /// The session goes with its program ended: the holder may leave too.
    pub(crate) fn release(&self) {
        if !self.hold.abandoned.load(Ordering::SeqCst) {
            let _ = self.hold.control.release();
        }
    }

    /// Let go without ending anything, as a daemon that dies does.
    pub(crate) fn abandon(&self) {
        self.hold.abandoned.store(true, Ordering::SeqCst);
        self.hold.control.abandon();
    }

    pub(crate) fn note(&self, blob: &[u8]) {
        if let Err(error) = self.hold.control.note(blob) {
            tracing::debug!(target: "molf_session::pty", "no note: {error}");
        }
    }

    pub(crate) fn checkpoint(&self, shared: &Shared) {
        checkpoint(shared, &self.hold);
    }

    /// A checkpoint of any blob, as a daemon of another engine would leave.
    #[cfg(test)]
    pub(crate) fn checkpoint_raw(&self, offset: u64, blob: &[u8]) {
        self.hold.control.checkpoint(offset, blob).unwrap();
        self.hold.checkpointed.store(offset, Ordering::Release);
    }
}

/// Everything up to what the engine has been fed, as one snapshot. The
/// offset and the snapshot are taken under the engine lock, which is where
/// the reader counts what it feeds: they describe the same bytes.
fn checkpoint(shared: &Shared, hold: &Hold) {
    let sent = hold.control.checkpoint_with(|| {
        let term = shared.term.lock().unwrap();
        let fed = shared.fed.load(Ordering::Acquire);
        match term.snapshot() {
            Ok(blob) => Some((fed, blob)),
            Err(error) => {
                tracing::warn!(target: "molf_session::pty", session = shared.id.0, "no snapshot: {error}");
                None
            }
        }
    });
    match sent {
        Ok(Some(fed)) => hold.checkpointed.store(fed, Ordering::Release),
        Ok(None) => {}
        Err(error) => tracing::debug!(target: "molf_session::pty", session = shared.id.0, "no checkpoint: {error}"),
    }
}

/// The holder's log, appended to by every holder: a line each.
fn open_log(path: &Path) -> Option<File> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| tracing::warn!("holder log {} not opened: {error}", path.display()))
        .ok()
}

/// What the program reads with TIOCGWINSZ. The pixel fields are the
/// engine's nominal cell (see [`ghostty_vt::NOMINAL_CELL_PIXELS`]),
/// computed wide: 8 × 8192 columns does not fit a u16.
fn winsize(size: Size) -> libc::winsize {
    let (width, height) = ghostty_vt::NOMINAL_CELL_PIXELS;
    let pixels = |cells: u16, per_cell: u32| u16::try_from(u32::from(cells) * per_cell).unwrap_or(u16::MAX);
    libc::winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: pixels(size.cols, width),
        ws_ypixel: pixels(size.rows, height),
    }
}

pub(crate) fn exit_of(status: i32) -> Exit {
    if libc::WIFEXITED(status) {
        Exit::Code(libc::WEXITSTATUS(status))
    } else if libc::WIFSIGNALED(status) {
        Exit::Signal(libc::WTERMSIG(status))
    } else {
        Exit::Unknown
    }
}

/// The reader and the writer. Both hold the session's shared part; neither
/// holds the `Session`, whose drop is what ends the program.
pub(crate) fn spawn_threads(shared: &Arc<Shared>, ends: Ends, loud: Vec<u8>) {
    let Ends { writer: writer_master, reader, hold, exited } = ends;
    let id = shared.id;
    let writer = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-in-{}", id.0))
        .spawn(move || write_queued(&writer.input, writer_master))
        .expect("pty writer thread");

    let reading = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-{}", id.0))
        .spawn(move || {
            // What the daemon before had not yet read is output like any
            // other: the program asked its questions to whoever reads.
            if !loud.is_empty() {
                reading.feed(&loud);
                reading.emit(Event::Output);
            }
            let exit = match exited {
                Some(status) => exit_of(status),
                None => read_from_holder(&reading, &hold, reader),
            };
            reading.input.close();
            *reading.exit.lock().unwrap() = Some(exit);
            reading.emit(Event::Output);
            reading.emit(Event::Exited(exit));
        })
        .expect("pty reader thread");
}

/// Output until the program's end, which only the holder sees: its `EXIT`,
/// or the holder itself gone — killed by hand, which is the session closed.
fn read_from_holder(shared: &Shared, hold: &Hold, mut reader: Reader) -> Exit {
    let due = |shared: &Shared| shared.fed.load(Ordering::Acquire) - hold.checkpointed.load(Ordering::Acquire);
    loop {
        match reader.next(Some(CHECKPOINT_IDLE)) {
            Ok(Next::Message(Message::Out(bytes))) => {
                // `MOLF_LOG=molf_session::pty=trace`; the head is built only then.
                tracing::trace!(target: "molf_session::pty", session = shared.id.0, bytes = bytes.len(), head = ?String::from_utf8_lossy(&bytes[..bytes.len().min(80)]), "read");
                shared.feed(&bytes);
                shared.emit(Event::Output);
                if due(shared) >= CHECKPOINT_EVERY {
                    checkpoint(shared, hold);
                }
            }
            Ok(Next::Message(Message::Exit(status))) => return exit_of(status),
            Ok(Next::Idle) => {
                if due(shared) > 0 && !hold.abandoned.load(Ordering::SeqCst) {
                    checkpoint(shared, hold);
                }
            }
            Ok(Next::Closed) | Err(_) => return Exit::Unknown,
        }
    }
}

/// No pseudoconsole's handles to keep from a child: the daemon starts its
/// holders, and their descriptors are close-on-exec from birth.
pub(crate) fn start_guard() -> Option<std::sync::MutexGuard<'static, ()>> {
    None
}

/// Nothing to choose: there is one pty.
pub(crate) fn choose() {}

/// The daemon's environment, which is the login shell's (D208).
pub(crate) fn base_environment() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    std::env::vars_os().collect()
}

/// A pty takes the engine's bytes as they are.
pub(crate) fn key_bytes(_key: &str, _held: u8, _action: crate::KeyAction, encoded: Vec<u8>) -> Vec<u8> {
    encoded
}
