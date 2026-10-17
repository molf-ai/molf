//! "A daemon of my build, and a socket to it" — the one way every client on
//! this machine gets there: the window, the commands of `molf-server`, and
//! the proxy a window on another machine runs through `ssh` (DM1, D204).
//!
//! Whether a daemon runs and which build it is are read from its lock — held
//! for its whole life, with its pid and build written in it (D242,
//! `molf_platform::running`) — because a daemon of another build must never
//! be spoken to (D99, D204). Only then is the socket connected,
//! and the connection is kept and handed back: never one opened just to look,
//! which is a broken handshake in the daemon's log.
//!
//! A daemon inside a test holds no lock and writes no build; it is found by
//! its socket answering, which is why the socket is still tried when the
//! lock is free.
//!
//! The client still knows no executable: the caller hands in how a daemon is
//! started, usually [`spawn`] with the path of its `molf-server`.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use molf_platform::{
    Dirs,
    running::{self, Daemon},
    socket::UnixStream,
};

/// How long between looks at the socket while a daemon is starting. Measured
/// in the spike: 21 ms from "no daemon" to "connected".
const POLL: Duration = Duration::from_millis(10);

/// After this long with the lock still free the daemon is started once more:
/// the one before may have lost the race for the lock to a daemon that was
/// just then leaving, and left with it. Only while the lock is free — a
/// daemon that holds it is on its way, however slowly its login shell
/// answers (D208), and a second start would only lose the race.
const RESPAWN_AFTER: Duration = Duration::from_secs(2);

/// Why there is no socket to a daemon of this build.
#[derive(Debug)]
pub enum NoDaemon {
    /// A daemon of another build runs here (D204): `build` is its own, as
    /// written beside its lock, and `sessions` how many it has, counted by
    /// its processes (`None` where they could not be read, D223). It was
    /// not spoken to, and was left running.
    OtherBuild { build: String, sessions: Option<usize> },
    /// Nothing runs, and the caller asked not to start anything (PR16).
    NotRunning(io::Error),
    /// The daemon of another build was to be replaced and did not leave.
    NotStopped(io::Error),
    /// Starting one failed before it was on its way.
    NotStarted(io::Error),
    /// `cancel` was set while waiting for a daemon to answer.
    Cancelled,
    /// The lock stayed free longer than `give_up` all told, and no socket
    /// answered: every daemon started left before it served.
    GaveUp(Duration),
}

impl std::fmt::Display for NoDaemon {
    /// For logs and for a detail inside a catalogue message; a person reads
    /// the catalogue's sentence first.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoDaemon::OtherBuild { build, .. } => write!(f, "a daemon of build {build} runs here"),
            NoDaemon::NotRunning(error) => write!(f, "no daemon runs: {error}"),
            NoDaemon::NotStopped(error) => write!(f, "the daemon of another build did not stop: {error}"),
            NoDaemon::NotStarted(error) => write!(f, "cannot start the daemon: {error}"),
            NoDaemon::Cancelled => write!(f, "cancelled before a daemon answered"),
            NoDaemon::GaveUp(after) => write!(f, "no daemon stayed up for {} s", after.as_secs()),
        }
    }
}

impl std::error::Error for NoDaemon {}

/// How long [`ensure`] waits for a daemon to answer. By default for ever
/// (D66): a machine under load takes what it takes.
#[derive(Default)]
pub struct Wait {
    /// Set by someone else, it ends the wait: the person gave up, or
    /// whoever asked is gone.
    pub cancel: Option<Arc<AtomicBool>>,
    /// How long, all told, the lock may be seen free without a socket
    /// before the start is given up. A daemon on its way holds the lock
    /// and is not counted against it, however slow its login shell (D208);
    /// one that dies at start leaves the lock free, and without a bound is
    /// started again every two seconds for ever.
    pub give_up: Option<Duration>,
}

/// A socket to the daemon of `dirs`, of `build`.
///
/// A daemon of another build is named and left alone, unless `replace`:
/// then it is stopped first — every session in it ends (DM13) — and ours
/// started. With `start` `None` nothing is started: a window must not bring
/// back a daemon the person stopped (PR16), and a command that only looks
/// must not leave one behind. `start` must return once the daemon is on its
/// way, not once it serves; it is called again when the lock stays free,
/// and not at all while a daemon of this build holds the lock and has not
/// bound its socket yet.
///
/// Blocks, so a window calls it from a background thread; how long is
/// `wait`'s.
pub fn ensure(
    dirs: &Dirs,
    build: &str,
    mut start: Option<&mut dyn FnMut() -> io::Result<()>>,
    mut replace: bool,
    wait: &Wait,
) -> Result<UnixStream, NoDaemon> {
    let mut started_at: Option<Instant> = None;
    let mut free = Duration::ZERO;
    let mut looked = Instant::now();
    loop {
        let daemon = running::daemon(dirs);
        if let Daemon::Running { build: other, .. } = &daemon
            && other != build
        {
            if !replace {
                return Err(NoDaemon::OtherBuild { build: other.clone(), sessions: running::sessions(dirs) });
            }
            running::stop(dirs).map_err(NoDaemon::NotStopped)?;
            replace = false;
            continue;
        }
        // A lock whose record is not whole is a daemon coming or going
        // (D242): who would answer is not known, so nobody is asked yet.
        let answered = match daemon {
            Daemon::Changing => Err(io::Error::other("a daemon is starting or leaving")),
            _ => UnixStream::connect(dirs.socket()),
        };
        match answered {
            // Read again now that a socket answered: between the first
            // read and the connection the daemon may have left and another
            // build's taken its place. A daemon in a test holds no lock
            // and is taken as it answers.
            Ok(socket) => match running::daemon(dirs) {
                Daemon::Running { build: other, .. } if other != build => continue,
                Daemon::Changing => {}
                _ => return Ok(socket),
            },
            Err(error) if start.is_none() => return Err(NoDaemon::NotRunning(error)),
            Err(_) => {}
        }
        if wait.cancel.as_ref().is_some_and(|cancel| cancel.load(Ordering::Acquire)) {
            return Err(NoDaemon::Cancelled);
        }
        // The lock held and no socket yet: a daemon is on its way — bound
        // only once its login shell has answered (D208). Another start
        // would only lose the race for the lock; it is waited for, and
        // started anew only if the lock stays free without a socket.
        let held = running::lock_held(dirs).unwrap_or(false);
        if !held {
            free += looked.elapsed();
            if let Some(limit) = wait.give_up.filter(|limit| free >= *limit) {
                return Err(NoDaemon::GaveUp(limit));
            }
            if let Some(start) = start.as_mut()
                && started_at.is_none_or(|at| at.elapsed() > RESPAWN_AFTER)
            {
                start().map_err(NoDaemon::NotStarted)?;
                started_at = Some(Instant::now());
            }
        }
        looked = Instant::now();
        std::thread::sleep(POLL);
    }
}

/// `server daemon` on the directories of `dirs`, so the daemon and whoever
/// started it look at the same files (A1). Started unconditionally: the lock
/// sorts out on the daemon's side which of several started at once gets to
/// serve (DM2). Its standard output is nobody's — the proxy's is the
/// protocol — and its error output is the starter's until it detaches,
/// so a daemon that cannot even get that far says so where someone looks.
///
/// On Windows there is no fork to detach with: the daemon is started apart
/// from the outset (`molf_platform::windows::spawn_detached`), and opens its
/// own log for its error output.
#[cfg(windows)]
pub fn spawn(server: &Path, dirs: &Dirs) -> io::Result<()> {
    let mut args = vec!["daemon".to_string()];
    args.extend(dirs.as_args());
    molf_platform::windows::spawn_detached(server, &args).map(drop)
}

#[cfg(unix)]
pub fn spawn(server: &Path, dirs: &Dirs) -> io::Result<()> {
    std::process::Command::new(server)
        .arg("daemon")
        .args(dirs.as_args())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
        // The child forks and its parent half exits at once; waiting for it
        // leaves no zombie behind.
        .and_then(|mut child| child.wait())
        .map(drop)
}

/// Why there is no `molf-server` beside the running executable.
#[derive(Debug)]
pub enum NoServer {
    /// The running executable could not be named, or the server beside it
    /// not run.
    NoExecutable(io::Error),
    /// Nothing at the place it should be.
    Missing(PathBuf),
}

impl std::fmt::Display for NoServer {
    /// For logs and for a detail inside a catalogue message; a person who
    /// is told only this reads a catalogue sentence of each variant.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoServer::NoExecutable(error) => write!(f, "this executable has no path: {error}"),
            NoServer::Missing(path) => write!(f, "{} is missing", path.display()),
        }
    }
}

impl std::error::Error for NoServer {}

impl From<NoServer> for io::Error {
    fn from(error: NoServer) -> Self {
        match error {
            NoServer::NoExecutable(error) => error,
            missing @ NoServer::Missing(_) => io::Error::new(io::ErrorKind::NotFound, missing.to_string()),
        }
    }
}

/// `molf-server` beside the running executable: one delivery, one build
/// (D99). A helper, not a rule: which file starts a daemon or goes to
/// another host is still the caller's to say — the window and its
/// command line take this one, `molf-server` takes itself.
pub fn server_beside_exe() -> Result<PathBuf, NoServer> {
    let server = std::env::current_exe()
        .map_err(NoServer::NoExecutable)?
        .with_file_name(format!("molf-server{}", std::env::consts::EXE_SUFFIX));
    if server.is_file() { Ok(server) } else { Err(NoServer::Missing(server)) }
}
