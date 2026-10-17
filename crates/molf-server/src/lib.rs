//! The daemon: it owns the ptys, the engine and the list of sessions, and it
//! outlives every window that shows them (A2).
//!
//! The window comes to it and goes; the work goes on. Nothing here knows GPUI
//! or a layout, and nothing here produces a sentence a person reads: what
//! crosses the wire is codes and data (L3).
//!
//! This library is the daemon; `main.rs` is the program that runs it and the
//! commands beside it (`cli.rs`, `proxy.rs`, `login.rs`, the hook), whose
//! modules it declares itself. The library is a library so that tests — this
//! package's and the phone core's — can run the same daemon inside their own
//! process (`run_in_process`).

mod adapters;
mod agent;
mod clock;
mod compress;
mod convert;
mod cwd;
mod entry;
mod hub;
mod launch;
mod lifecycle;
mod names;
mod net;
mod process_watch;
mod pump;
mod registry;
mod seat;
mod server;
mod settings;
mod signal;
pub mod timing;
mod tracker;
mod tray;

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

/// Runs as the daemon: detach, take the lock, bind, serve, and leave when
/// the hub says so. Returns only when another daemon already holds the lock.
/// `tray` starts the tray's process (TR2); `None` runs without one. `build`
/// is the build's identifier (D204), written into the lock with the pid. `settle` runs
/// once this process is the daemon and before anyone is served, on its only
/// thread: where the environment is made the login shell's (D208).
pub fn run(
    dirs: Dirs,
    tray: Option<StartTray>,
    build: &str,
    timing: Timing,
    settle: impl FnOnce(),
) -> std::io::Result<()> {
    lifecycle::daemonise(&dirs)?;
    abort_on_panic();
    // The lock decides which of several daemons started at the same moment
    // gets to be the daemon. Every loser must leave before touching the
    // socket file: unlinking a socket the winner just bound is how you end up
    // with two daemons serving two different sets of sessions (DM2).
    let Some(lock) = lifecycle::try_lock(&dirs, build)? else {
        return Ok(());
    };
    // The ConPTY is chosen from the environment the daemon was started
    // with, where `MOLF_CONPTY` is; after the log took stderr, so the
    // choice is in it.
    molf_session::choose_conpty();
    settle();
    let listener = lifecycle::bind(&dirs, &lock)?;
    // After `bind`: the helper's first act is to connect.
    let (daemon, leaving) = Daemon::assemble(dirs, tray, Box::new(SystemAddresses), timing);
    #[cfg(unix)]
    stop_on_sigterm(daemon.hub.clone())?;
    #[cfg(windows)]
    stop_on_leave_event(daemon.hub.clone())?;
    let hub = daemon.hub.clone();
    tracing::info!(build, run = %hub.run, socket = %hub.dirs.socket().display(), "listening");
    std::thread::Builder::new().name("accept".into()).spawn(move || server::listen(listener, hub))?;
    let _ = leaving.recv();
    lock.clear();
    daemon.close();
    // The lock goes with the process; nothing after this needs it.
    std::process::exit(0)
}

/// The same orderly stop on Windows, asked through the daemon's leave event
/// (`molf_platform::windows::LeaveEvent`), named by the pid in the lock's
/// record: whoever reads the record can ask, whatever its build (D242).
#[cfg(windows)]
fn stop_on_leave_event(hub: Arc<hub::Hub>) -> std::io::Result<()> {
    let event = molf_platform::windows::LeaveEvent::create("daemon")?;
    std::thread::Builder::new().name("leave".into()).spawn(move || {
        event.wait();
        tracing::info!("shutting down: asked to leave");
        hub.shutdown();
    })?;
    Ok(())
}

/// Where the SIGTERM handler writes its byte: the write end of a pipe a
/// thread of the daemon reads.
#[cfg(unix)]
static TERM_PIPE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

#[cfg(unix)]
extern "C" fn on_sigterm(_: libc::c_int) {
    // Only what is async-signal-safe: one `write`.
    let fd = TERM_PIPE.load(Ordering::Relaxed);
    // SAFETY: a plain syscall on a descriptor that lives as long as the
    // process.
    unsafe { libc::write(fd, [1u8].as_ptr().cast(), 1) };
}

/// SIGTERM is the same orderly stop as `Shutdown` (DM4): every client hears
/// `ShuttingDown` first. It is how a client of another build stops this
/// daemon — `molf --stop`, `proxy --replace`, Restart in a window, which
/// cannot speak its protocol (D204) — and how a service manager does;
/// killed outright, every window of this build would take the end for a
/// crash and start the daemon again within a second (PR16). A handler,
/// not a mask and `sigwait`: a blocked signal stays blocked across `exec`,
/// in every session the daemon starts.
#[cfg(unix)]
fn stop_on_sigterm(hub: Arc<hub::Hub>) -> std::io::Result<()> {
    use std::{io::Read as _, os::fd::FromRawFd as _};
    let mut ends = [0; 2];
    // SAFETY: plain syscalls; both ends are owned right after.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    for end in ends {
        // SAFETY: as above, on descriptors just made.
        unsafe { libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let mut reader = unsafe { std::fs::File::from_raw_fd(ends[0]) };
    TERM_PIPE.store(ends[1], Ordering::Relaxed);
    let handler = on_sigterm as extern "C" fn(libc::c_int);
    // SAFETY: the handler only writes to a pipe.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    std::thread::Builder::new().name("sigterm".into()).spawn(move || {
        if reader.read(&mut [0u8]).is_ok_and(|n| n > 0) {
            tracing::info!("shutting down on SIGTERM");
            hub.shutdown();
        }
    })?;
    Ok(())
}

/// The same daemon inside the calling process, without detaching and without
/// the lock, on the socket of `dirs` — for tests, which each get their own
/// (DM7). Leaving closes everything the daemon owns but does not end the
/// process: the test runner is not the daemon's to end.
pub fn run_in_process(dirs: Dirs) -> std::io::Result<InProcess> {
    run_in_process_with(dirs, Box::new(SystemAddresses), Timing::default())
}

/// As `run_in_process`, with the interfaces' addresses coming from
/// `addresses` instead of the kernel: a test makes an interface appear.
pub fn run_in_process_with(
    dirs: Dirs,
    addresses: Box<dyn AddressSource>,
    timing: Timing,
) -> std::io::Result<InProcess> {
    dirs.ensure_runtime()?;
    let _ = std::fs::remove_file(dirs.socket());
    let listener = molf_platform::socket::UnixListener::bind(dirs.socket())?;
    let (daemon, leaving) = Daemon::assemble(dirs, None, addresses, timing);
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

    /// A hook event, as if an agent adapter had delivered it.
    pub fn agent_event(&self, event: molf_agents::HookEvent) {
        self.hub.agent_event(event);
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

/// Everything that lives as long as the daemon, in one place: the hub, the
/// watch on `daemon.json` and the listener for agent hooks. Dropped nowhere
/// by accident, and closed in one order.
struct Daemon {
    hub: Arc<Hub>,
    _config: DaemonConfigFile,
    hooks: Option<molf_agents::ListenerHandle>,
}

impl Daemon {
    /// The daemon's parts, and the channel on which the hub says it is time
    /// to leave.
    fn assemble(
        dirs: Dirs,
        tray: Option<StartTray>,
        addresses: Box<dyn AddressSource>,
        timing: Timing,
    ) -> (Self, Receiver<()>) {
        let config = settings::open(&dirs);
        // The shim and the hook socket before any session: a pty started without
        // them would run an agent nobody hears from (DM15).
        let agents = Arc::new(std::sync::Mutex::new(Vec::new()));
        adapters::install(&dirs, agents.clone(), |_| {});
        let launcher = Launcher::install(&dirs);
        let (leave, leaving) = channel();
        let hub = Hub::new(hub::Parts {
            dirs,
            config: config.config(),
            launcher,
            tray: tray::Tray::new(tray),
            leaving: leave,
            addresses,
            settings: config.file(),
            agents,
            timing,
        });
        config.attach(&hub);
        let hooks = adapters::listen(&hub);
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
        (Self { hub, _config: config, hooks }, leaving)
    }

    /// The socket first, so that nobody new arrives; then the hooks, whose
    /// listener is taken out of the hub's reach before it is stopped; then
    /// what is still to be written to the clients.
    fn close(self) {
        let _ = std::fs::remove_file(self.hub.dirs.socket());
        self.hub.net().stop();
        if let Some(hooks) = self.hooks {
            hooks.shutdown();
        }
        self.hub.drain_outboxes();
        tracing::info!("leaving");
    }
}

/// A panic anywhere ends the daemon. Unwinding would leave a poisoned lock
/// behind — every later call on it panics in turn — or a dead helper thread
/// such as the clock, and the result is a daemon that accepts connections
/// and serves none of them. Dying is the recovery that is designed: the next
/// window starts a new daemon — empty (DM13), but one that works.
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
