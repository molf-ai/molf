//! The daemon: it keeps the engine and the list of sessions, whose ptys
//! their holders own, and it outlives every window that shows them (A2).
//!
//! The window comes to it and goes; the work goes on. Nothing here knows GPUI
//! or a layout, and nothing here produces a sentence a person reads: what
//! crosses the wire is codes and data (L3).
//!
//! This library is the daemon; `main.rs` is the program that runs it and the
//! commands beside it (`cli.rs`, `proxy.rs`, `login.rs`), whose
//! modules it declares itself. The library is a library so that tests — this
//! package's and the phone core's — can run the same daemon inside their own
//! process (`run_in_process`).

mod agent;
mod clock;
mod compress;
mod convert;
mod cwd;
mod entry;
mod hub;
mod launch;
mod lifecycle;
pub mod master;
mod names;
mod net;
mod presence;
mod pump;
mod registry;
mod seat;
mod server;
mod settings;
mod signal;
pub mod timing;
mod tracker;
mod tray;

use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, channel},
};

use molf_platform::Dirs;
use molf_proto::{SessionId, SessionInfo};

use crate::{hub::Hub, launch::Launcher, settings::DaemonConfigFile};
pub use crate::{
    net::{
        accept::HANDSHAKES,
        listen::{AddressSource, LOOPBACK, SystemAddresses},
    },
    timing::Timing,
    tray::StartTray,
};

/// What the daemon itself writes where a person reads it — on a screen,
/// seen by every client alike. The library has no catalogue (L3); the
/// program that runs it hands the words in from its own.
#[derive(Debug, Clone)]
pub struct Words {
    /// The dim line on a screen whose earlier output could not be restored.
    pub history_lost: String,
}

impl Words {
    /// The keys themselves, for a daemon inside a test.
    pub fn for_tests() -> Self {
        Self { history_lost: "terminal-history-lost".into() }
    }
}

/// Runs as the worker, under the master (`master.rs`): bind, take over the
/// holders a daemon before left, serve, and leave when the hub says so —
/// always with exit code 0, the one way out on purpose; a panic aborts,
/// and the master starts another worker. `tray` starts the tray's process
/// (TR2); `None` runs without one. `build` is the build's identifier
/// (D204). `settle` runs before anyone is served, on the only thread: where
/// the environment is made the login shell's (D208).
pub fn worker(
    dirs: Dirs,
    tray: Option<StartTray>,
    build: &str,
    timing: Timing,
    words: Words,
    settle: impl FnOnce(),
) -> std::io::Result<()> {
    abort_on_panic();
    molf_platform::process::raise_file_limit();
    // The ConPTY is chosen from the environment the daemon was started
    // with, where `MOLF_CONPTY` is; after the log took stderr, so the
    // choice is in it.
    molf_session::choose_conpty();
    settle();
    // The master holds the lock, which is what makes replacing a socket
    // left behind safe here.
    let listener = lifecycle::bind(&dirs)?;
    // Beside this program and nowhere else (DM16): the holder is part of
    // the build, and a session must not run under another build's.
    let holder = std::env::current_exe().map(|exe| molf_hold::beside(&exe))?;
    if !holder.is_file() {
        tracing::error!(holder = %holder.display(), "no molf-hold beside this program: sessions will not start");
    }
    let (daemon, leaving) = Daemon::assemble(dirs, holder, tray, Box::new(SystemAddresses), timing, words);
    // The same orderly stop as `Shutdown` (DM4): every client hears
    // `ShuttingDown` first. It is how `molf --stop` and a service manager
    // stop it, through the master; killed outright, every window of this
    // build would take the end for a crash and start the daemon again
    // within a second (PR16).
    let asked = daemon.hub.clone();
    molf_platform::process::on_leave("daemon", move || {
        tracing::info!("shutting down: asked to leave");
        asked.shutdown();
    })?;
    // A window of another build replaces this daemon with its own, and the
    // sessions stay (holders.md, «Окно ставит свою сборку»).
    let asked = daemon.hub.clone();
    molf_platform::process::on_restart("daemon", move || {
        tracing::info!("restarting: asked to leave for another build");
        asked.restart();
    })?;
    // The master is the worker's parent and its standard input's other
    // end. Killed on its own, it takes the lock with it, and the next
    // window would start a second daemon beside this one — whose worker
    // takes every holder away from under this one's clients. So the worker
    // takes the lock itself and goes on: the sessions are what matters, and
    // they are here. Somebody quicker holds it already: this worker leaves
    // the sessions to that daemon, as a restart does.
    let orphaned: Arc<std::sync::Mutex<Option<lifecycle::DaemonLock>>> = Arc::default();
    let (asked, kept, dirs, build_) =
        (daemon.hub.clone(), orphaned.clone(), daemon.hub.dirs.clone(), build.to_string());
    molf_platform::process::on_input_closed(move || match take_orphaned_lock(&dirs, &build_) {
        Ok(Some(lock)) => {
            tracing::warn!("the master is gone; the worker holds the lock now");
            *kept.lock().unwrap() = Some(lock);
        }
        Ok(None) => {
            tracing::warn!("the master is gone and another daemon holds the lock; leaving it the sessions");
            asked.restart();
        }
        Err(error) => tracing::warn!("the master is gone; the lock was not taken: {error}"),
    });
    let hub = daemon.hub.clone();
    tracing::info!(build, run = %hub.run, socket = %hub.dirs.socket().display(), "listening");
    std::thread::Builder::new().name("accept".into()).spawn(move || server::listen(listener, hub))?;
    let _ = leaving.recv();
    daemon.close();
    if let Some(lock) = orphaned.lock().unwrap().take() {
        lock.clear();
    }
    std::process::exit(0)
}

/// The lock the master held, taken over by its worker. Somebody else holds
/// it only if they hold it for longer than a look: `running::lock_held`
/// takes it shared for an instant — a window or a CLI asking for the daemon
/// just as the master dies — and a single try took that look for another
/// daemon and left the sessions to nobody (seen on a loaded Mac).
fn take_orphaned_lock(dirs: &Dirs, build: &str) -> std::io::Result<Option<lifecycle::DaemonLock>> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        match lifecycle::try_lock(dirs, build)? {
            Some(lock) => return Ok(Some(lock)),
            None if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(10)),
            None => return Ok(None),
        }
    }
}

/// The same daemon inside the calling process, without detaching and without
/// the lock, on the socket of `dirs` — for tests, which each get their own
/// (DM7). Leaving closes everything the daemon owns but does not end the
/// process: the test runner is not the daemon's to end.
/// `holder` is the `molf-hold` its sessions start under: a test process
/// has none beside it (`molf_hold::built_for_tests` builds one).
pub fn run_in_process(dirs: Dirs, holder: PathBuf) -> std::io::Result<InProcess> {
    run_in_process_with(dirs, holder, Box::new(SystemAddresses), Timing::default())
}

/// As `run_in_process`, with the interfaces' addresses coming from
/// `addresses` instead of the kernel: a test makes an interface appear.
pub fn run_in_process_with(
    dirs: Dirs,
    holder: PathBuf,
    addresses: Box<dyn AddressSource>,
    timing: Timing,
) -> std::io::Result<InProcess> {
    dirs.ensure_runtime()?;
    let _ = std::fs::remove_file(dirs.socket());
    let listener = molf_platform::socket::UnixListener::bind(dirs.socket())?;
    let (daemon, leaving) = Daemon::assemble(dirs, holder, None, addresses, timing, Words::for_tests());
    let hub = daemon.hub.clone();
    let serving = hub.clone();
    std::thread::spawn(move || server::listen(listener, serving));
    let left = Arc::new(AtomicBool::new(false));
    let flag = left.clone();
    std::thread::spawn(move || {
        if leaving.recv().is_ok() {
            daemon.close();
            flag.store(true, Ordering::Release);
        }
    });
    Ok(InProcess { hub, left })
}

/// A daemon running inside a test, and what the test may look at of it.
pub struct InProcess {
    hub: Arc<Hub>,
    left: Arc<AtomicBool>,
}

impl InProcess {
    /// The list, as a window that asked for it would see it.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        self.hub.snapshot()
    }

    pub fn has_session(&self, id: SessionId) -> bool {
        self.hub.find(id).is_ok()
    }

    /// A status report, as if a program in the session had printed it
    /// (OSC 7501). Ignored for a session that does not exist.
    pub fn agent_status(&self, session: SessionId, report: molf_session::ProgramStatus) {
        if let Ok(entry) = self.hub.find(session) {
            self.hub.agent_status(&entry, &report);
        }
    }

    /// Leaves as a daemon that crashes does: no holder hears a word, and
    /// the next daemon on these directories takes the sessions over.
    pub fn crash(&self) {
        self.hub.abandon_all();
    }

    /// Leaves for another daemon, the sessions kept (`Hub::restart`).
    pub fn restart(&self) {
        self.hub.restart();
    }

    /// Whether the daemon has decided to leave and closed what it owns.
    pub fn has_left(&self) -> bool {
        self.left.load(Ordering::Acquire)
    }

    /// The addresses the daemon listens on for phones right now (MB5).
    pub fn net_addrs(&self) -> Vec<std::net::SocketAddr> {
        self.hub.net().bound()
    }

    /// The daemon's own certificate fingerprint, once the network is on.
    pub fn net_fingerprint(&self) -> Option<String> {
        self.hub.net().identity_fingerprint().map(|fp| fp.to_string())
    }

    /// Asks the network side to look at the interfaces now rather than at
    /// its next five-second look.
    pub fn poke_net(&self) {
        self.hub.net().poke();
    }
}

/// A test's daemon ends its sessions with it. A session belongs to its
/// holder, which outlives a test's process as it outlives a daemon's: left
/// alone, every test would leave its programs running.
impl Drop for InProcess {
    fn drop(&mut self) {
        self.hub.hang_up_all();
    }
}

/// Everything that lives as long as the daemon, in one place: the hub and
/// the watch on `daemon.json`. Dropped nowhere by accident, and closed in
/// one order.
struct Daemon {
    hub: Arc<Hub>,
    _config: DaemonConfigFile,
}

impl Daemon {
    /// The daemon's parts, and the channel on which the hub says it is time
    /// to leave.
    fn assemble(
        dirs: Dirs,
        holder: PathBuf,
        tray: Option<StartTray>,
        addresses: Box<dyn AddressSource>,
        timing: Timing,
        words: Words,
    ) -> (Self, Receiver<()>) {
        let config = settings::open(&dirs);
        let launcher = Launcher::install(&dirs, holder);
        let (leave, leaving) = channel();
        let hub = Hub::new(hub::Parts {
            dirs,
            config: config.config(),
            launcher,
            tray: tray::Tray::new(tray),
            leaving: leave,
            addresses,
            settings: config.file(),
            timing,
            words,
        });
        config.attach(&hub);
        // Before the first client: a window that comes sees the sessions
        // that were there before.
        hub.adopt_holders();
        hub.net().start();

        let pumping = hub.clone();
        std::thread::Builder::new().name("pump".into()).spawn(move || pump::run(pumping)).expect("pump thread");
        let compressing = hub.clone();
        std::thread::Builder::new()
            .name("compress".into())
            .spawn(move || compress::run(compressing))
            .expect("compress thread");
        // A daemon started by a command that then never connects must not stay
        // for ever; one started by a window is kept alive by its connection.
        hub.consider_idle_exit();
        (Self { hub, _config: config }, leaving)
    }

    /// The socket first, so that nobody new arrives; then what is still to
    /// be written to the clients.
    fn close(self) {
        let _ = std::fs::remove_file(self.hub.dirs.socket());
        // A stop got as far as here: the next daemon need not end anything —
        // unless a holder is still there, its program not over within the
        // stop's wait (a Git Bash on Windows, whose close takes the grace of
        // WIN9; anything that ignores SIGHUP on Unix). Then the file stays,
        // and the next daemon ends it rather than bring the session back.
        let holders_left = std::fs::read_dir(self.hub.dirs.holders())
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| molf_hold::parse_socket_name(&entry.path()).is_some());
        if !holders_left {
            let _ = std::fs::remove_file(self.hub.dirs.stopping());
        }
        self.hub.net().stop();
        self.hub.drain_outboxes();
        tracing::info!("leaving");
    }
}

/// A panic anywhere ends the worker. Unwinding would leave a poisoned lock
/// behind — every later call on it panics in turn — or a dead helper thread
/// such as the clock, and the result is a daemon that accepts connections
/// and serves none of them. Dying is the recovery that is designed: the
/// master starts another worker, which takes the sessions over from their
/// holders. `abort` is not exit code 0, so the master never takes it for a
/// worker that left on purpose.
///
/// A hook rather than `panic = "abort"` in the profile: a profile is the
/// whole workspace's, and the window, built from it too, need not go down
/// for a panic in one view.
fn abort_on_panic() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // The message and the place go to the daemon's log first.
        report(info);
        std::process::abort();
    }));
}
