//! A session's terminal as its holder (`molf-hold`) keeps it, the part
//! every system shares: where holders live,
//! starting one and connecting to one, the snapshots the daemon leaves with
//! it, and the threads that read the program's output from it and write
//! the program's input.
//!
//! What differs is how input and size reach the program. On Unix the holder
//! passes the pty's master, and the daemon writes and resizes it itself
//! (`unix.rs`); on Windows only the holder can, and the daemon sends it
//! `INPUT` and `RESIZE` (`windows.rs`). There is one way to a holder, its
//! socket, and a session started a moment ago goes the same way as one
//! adopted after a restart.

use std::{
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use molf_hold::client::{self, Control, Held, Message, Next, Reader};

use super::exit_of;
use crate::{Event, Exit, Kept, Launch, PtyId, Shared, Size, input::write_queued};

/// A snapshot after this much output: what a new daemon replays on
/// top of the last one stays short.
const CHECKPOINT_EVERY: u64 = 1 << 20;
/// …and after this long without any, so a quiet screen is kept as it is.
const CHECKPOINT_IDLE: Duration = Duration::from_secs(2);

/// Where holders live and how they are started: given by the daemon, which
/// knows its runtime directory and its own files. There is no default: a
/// holder's directory is where the next daemon finds its sessions, and one
/// shared by guess — a fixed `/tmp/molf-hold-<uid>` for every test — is
/// where one daemon adopts another's.
#[derive(Debug, Clone)]
pub struct HoldPlace {
    /// The `molf-hold` program.
    pub exe: PathBuf,
    /// `runtime/h`, where every holder's socket is.
    pub dir: PathBuf,
    /// `hold.log`, for every holder's standard error; `None` drops it.
    pub log: Option<PathBuf>,
    /// Windows: the folder of molf's own ConPTY the holder loads, `None`
    /// for the system's. Unix reads nothing here.
    pub conpty: Option<PathBuf>,
}

/// What a session's threads and its handle share of the holder.
pub(super) struct Hold {
    pub(super) control: Control,
    /// Bytes of output at the last checkpoint, in the holder's numbering.
    checkpointed: AtomicU64,
    /// Let go on purpose: a drop must not end the program (a restart).
    abandoned: AtomicBool,
}

impl Hold {
    fn new(control: Control, checkpointed: u64) -> Arc<Self> {
        Arc::new(Self { control, checkpointed: AtomicU64::new(checkpointed), abandoned: AtomicBool::new(false) })
    }

    /// The holder hangs the terminal up as the system would (see
    /// `Session::kill`): only it reaps the program, so only it can be sure
    /// the pid is still the program's.
    pub(super) fn hang_up(&self) {
        if !self.abandoned.load(Ordering::SeqCst) {
            let _ = self.control.hang_up();
        }
    }

    /// The session goes with its program ended: the holder may leave too.
    pub(super) fn release(&self) {
        if !self.abandoned.load(Ordering::SeqCst) {
            let _ = self.control.release();
        }
    }

    /// Let go without ending anything, as a daemon that dies does.
    pub(super) fn abandon(&self) {
        self.abandoned.store(true, Ordering::SeqCst);
        self.control.abandon();
    }

    pub(super) fn note(&self, blob: &[u8]) {
        if let Err(error) = self.control.note(blob) {
            tracing::debug!(target: "molf_session::pty", "no note: {error}");
        }
    }

    /// A checkpoint of any blob, as a daemon of another engine would leave.
    #[cfg(test)]
    pub(super) fn checkpoint_raw(&self, offset: u64, blob: &[u8]) {
        // The reader's own checkpoint of these bytes, once they have been
        // quiet for `CHECKPOINT_IDLE`, goes first: one that passed its
        // check before this and wrote after would cover the blob with a
        // readable snapshot (seen on a loaded Mac).
        let deadline = std::time::Instant::now() + 5 * CHECKPOINT_IDLE;
        while self.checkpointed.load(Ordering::Acquire) < offset && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.control.checkpoint(offset, blob).unwrap();
        self.checkpointed.store(offset, Ordering::Release);
    }
}

/// What the threads take. `W` is where the program's input goes: the pty's
/// master on Unix, the holder on Windows.
pub(crate) struct Ends<W> {
    pub(super) writer: W,
    pub(super) reader: Reader,
    pub(super) hold: Arc<Hold>,
    /// The program ended before this daemon came: its status.
    pub(super) exited: Option<i32>,
}

/// A holder connected to and not yet a session: what the daemon checks
/// before taking it.
pub struct Pending {
    pub(super) held: Held,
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

/// Connects to the holder at `socket` — after a restart, or after a crash —
/// waiting at most `within` for each part of its greeting. Nothing is taken
/// until the session adopts it; what refuses says why, for the daemon to
/// decide what becomes of the holder.
pub(super) fn connect(socket: &Path, within: Duration) -> Result<Pending, client::Refused> {
    Ok(Pending { held: client::connect(socket, within)? })
}

/// Starts a holder of `size` with `program` on it, in the launch's folder,
/// and connects to it. `environment` gives the holder the program's
/// environment; the holder hands it on.
pub(super) fn start(
    id: PtyId,
    launch: &Launch,
    size: Size,
    program: &str,
    environment: impl FnOnce(&mut Command),
) -> io::Result<Held> {
    let place = &launch.hold;
    let name = molf_hold::new_name();
    let spawn = client::Spawn {
        dir: &place.dir,
        name: &name,
        id: id.0,
        cols: size.cols,
        rows: size.rows,
        conpty: place.conpty.as_deref(),
        program,
        args: &launch.args,
    };
    let mut command = client::command(&place.exe, &spawn);
    command.current_dir(&launch.cwd);
    environment(&mut command);
    let log = place.log.as_deref().and_then(open_log);
    // One start at a time in this process (`spawn_guard`), and only the
    // start: the wait for `ready` and the connection after it need none.
    let starting = {
        let _one_at_a_time = super::start_guard();
        client::spawn(command, log)?
    };
    starting.finish(&spawn.path())
}

/// A connected holder taken apart for a session.
pub(super) struct Split {
    pub(super) hold: Arc<Hold>,
    pub(super) reader: Reader,
    pub(super) kept: Kept,
    /// The program's pid, from the hello.
    pub(super) child: i32,
    /// The program ended before this daemon came: its status.
    pub(super) exited: Option<i32>,
    /// The pty's master, passed with the hello.
    #[cfg(unix)]
    pub(super) master: File,
}

pub(super) fn split(held: Held) -> Split {
    #[cfg(unix)]
    let Held { hello, master, snapshot, note: _, tail, reader, control } = held;
    #[cfg(windows)]
    let Held { hello, snapshot, note: _, tail, reader, control } = held;
    let hold = Hold::new(control, if snapshot.is_empty() { 0 } else { hello.base });
    Split {
        hold,
        reader,
        kept: Kept { snapshot, tail, base: hello.base, lost: hello.lost },
        child: hello.child,
        exited: hello.exit,
        #[cfg(unix)]
        master,
    }
}

/// The program's environment on top of the daemon's (Unix: the login
/// shell's): what identifies the session, then the launch's own.
#[cfg(unix)]
pub(super) fn session_env(id: PtyId, launch: &Launch, command: &mut Command) {
    command
        .envs(super::default_env(id, launch.image_storage > 0))
        .envs(launch.env.iter().map(|(key, value)| (key, value)));
    for name in &launch.unset {
        command.env_remove(name);
    }
}

/// Everything up to what the engine has been fed, as one snapshot. The
/// offset and the snapshot are taken under the engine lock, which is where
/// the reader counts what it feeds: they describe the same bytes.
pub(super) fn checkpoint(shared: &Shared, hold: &Hold) {
    let sent = hold.control.checkpoint_with(|| {
        let term = shared.term.lock().unwrap();
        let fed = shared.fed.load(Ordering::Acquire);
        // The marks in front of the screen, at their rows on the primary
        // screen of this snapshot — under a full-screen program
        // too: the engine's blob does not keep them.
        let marks = shared.marks.lock().unwrap().primary(&term);
        match term.snapshot_after(crate::marks::header(&marks)) {
            // The holder would take it for garbage and let the daemon go.
            // Pictures alone can weigh so much, when the settings let them.
            Ok(blob) if blob.len() > client::MOST_CHECKPOINTED => {
                tracing::warn!(target: "molf_session::pty", session = shared.id.0, bytes = blob.len(), "the snapshot is too large to keep");
                None
            }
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

/// The reader and the writer. Both hold the session's shared part; neither
/// holds the `Session`, whose drop is what ends the program.
pub(crate) fn spawn_threads<W: Write + Send + 'static>(shared: &Arc<Shared>, ends: Ends<W>, loud: Vec<u8>) {
    let Ends { writer: input, reader, hold, exited } = ends;
    let id = shared.id;
    let writer = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-in-{}", id.0))
        .spawn(move || write_queued(&writer.input, input))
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
