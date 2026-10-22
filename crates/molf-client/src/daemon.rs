//! "A daemon of my protocol, and a socket to it" — the one way every client
//! on this machine gets there: the window, the commands of `molf-server`,
//! and the proxy a window on another machine runs through `ssh` (DM1, D204).
//!
//! Whether a daemon runs and which protocol it speaks are read from its lock
//! — held for its whole life, with its pid, build and the protocol's
//! fingerprint written in it (D242, `molf_platform::running`) — because a
//! daemon of another protocol must never be spoken to (D99, D204). One of
//! another build with the same fingerprint is ours to speak to (D286): a
//! window of last week keeps working with today's daemon, and today's
//! window with the daemon left running from last week. Only then is the
//! socket connected,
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

/// Why there is no socket to a daemon of this protocol.
#[derive(Debug)]
pub enum NoDaemon {
    /// A daemon of another protocol runs here (D204, D286) — always of
    /// another build too, hence the name: `build` is its own, as
    /// written beside its lock, and `sessions` how many it has, counted by
    /// its processes (`None` where they could not be read, D223). It was
    /// not spoken to, and was left running.
    /// `keeps`: its sessions have holders and outlive it — replacing it
    /// ends nothing (holders.md).
    OtherBuild { build: String, sessions: Option<usize>, keeps: bool },
    /// Nothing runs, and the caller asked not to start anything (PR16).
    NotRunning(io::Error),
    /// The daemon of another protocol was to be replaced and did not leave.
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
            NoDaemon::NotStopped(error) => write!(f, "the daemon of another protocol did not stop: {error}"),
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

/// A socket to the daemon of `dirs` that speaks the protocol of
/// fingerprint `wire` — [`molf_proto::WIRE`] outside tests — of whatever
/// build (D286).
///
/// A daemon of another protocol is named and left alone, unless `replace`:
/// then it is replaced by ours — its sessions kept when it has holders,
/// ended (DM13) when it is of a build before them. `bring` is this build,
/// given at the client's own start: a daemon of any other build that keeps
/// its sessions is replaced by ours then, whatever protocol it speaks
/// (holders.md, «Окно ставит свою сборку»); a reconnect brings nothing,
/// or two clients of two builds would replace each other in turn. With `start` `None` nothing is started: a window must not bring
/// back a daemon the person stopped (PR16), and a command that only looks
/// must not leave one behind. `start` must return once the daemon is on its
/// way, not once it serves; it is called again when the lock stays free,
/// and not at all while a daemon of this protocol holds the lock and has not
/// bound its socket yet.
///
/// Blocks, so a window calls it from a background thread; how long is
/// `wait`'s.
pub fn ensure(
    dirs: &Dirs,
    wire: &str,
    mut start: Option<&mut dyn FnMut() -> io::Result<()>>,
    mut bring: Option<&str>,
    mut replace: bool,
    wait: &Wait,
) -> Result<UnixStream, NoDaemon> {
    let mut started_at: Option<Instant> = None;
    let mut free = Duration::ZERO;
    let mut looked = Instant::now();
    loop {
        let daemon = running::daemon(dirs);
        if let Daemon::Running { build: other, wire: theirs, holders, .. } = &daemon {
            let keeps = holders.is_some();
            let foreign = theirs != wire;
            if keeps && (bring.is_some_and(|ours| ours != other) || (foreign && replace)) {
                // Signalled, never spoken to: the same to every build with
                // holders, whatever its protocol.
                running::restart(dirs).map_err(NoDaemon::NotStopped)?;
                (bring, replace) = (None, false);
                continue;
            }
            if foreign {
                if !replace {
                    // A daemon that keeps its sessions has none to count:
                    // replacing it ends nothing.
                    let sessions = if keeps { None } else { running::sessions(dirs) };
                    return Err(NoDaemon::OtherBuild { build: other.clone(), sessions, keeps });
                }
                running::stop(dirs).map_err(NoDaemon::NotStopped)?;
                replace = false;
                continue;
            }
        }
        // A lock whose record is not whole is a daemon coming or going
        // (D242): who would answer is not known, so nobody is asked yet.
        let answered = match daemon {
            Daemon::Changing => Err(io::Error::other("a daemon is starting or leaving")),
            _ => UnixStream::connect(dirs.socket()),
        };
        match answered {
            // Read again now that a socket answered: between the first
            // read and the connection the daemon may have left and one of
            // another protocol taken its place. A daemon in a test holds no lock
            // and is taken as it answers.
            Ok(socket) => match running::daemon(dirs) {
                Daemon::Running { wire: theirs, .. } if theirs != wire => continue,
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
pub fn spawn(server: &Path, dirs: &Dirs) -> io::Result<()> {
    let mut args = vec!["daemon".to_string()];
    args.extend(dirs.as_args());
    molf_platform::process::spawn_daemon(server, &args)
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
