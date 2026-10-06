//! The daemon: it owns the ptys, the engine and the list of sessions, and it
//! outlives every window that shows them (A2).
//!
//! The window comes to it and goes; the work goes on. Nothing here knows GPUI
//! or a layout, and nothing here produces a sentence a person reads: what
//! crosses the wire is codes and data (L3).

mod adapters;
mod agent;
mod awake;
mod chat;
mod chat_link;
mod clock;
mod compress;
mod config;
mod convert;
mod cwd;
mod entry;
mod hub;
mod launch;
mod lifecycle;
mod names;
mod probation;
mod process_watch;
mod pump;
mod registry;
mod remote;
mod reports;
mod seat;
mod server;
mod settings;
mod signal;
mod state;
mod tray;
mod uploads;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, channel},
};

use molf_platform::Dirs;
use molf_proto::{SessionId, SessionInfo};

use crate::{hub::Hub, launch::Launcher, settings::DaemonConfigFile};
use std::os::unix::process::CommandExt;

const UPGRADE_LOOK: std::time::Duration = std::time::Duration::from_secs(10);
const UPGRADE_EXIT: i32 = 75;
pub use crate::{
    remote::{
        accept::HANDSHAKES,
        listen::{AddressSource, LOOPBACK, ListenSpec, SystemAddresses},
    },
    tray::StartTray,
};
pub use molf_session::use_holder;

/// Runs as the daemon: detach, take the lock, bind, serve, and leave when
/// the hub says so. Returns only when another daemon already holds the lock.
/// `tray` starts the tray's process (TR2); `None` runs without one.
pub fn run(dirs: Dirs, tray: Option<StartTray>, foreground: bool) -> std::io::Result<()> {
    lifecycle::daemonise(&dirs, foreground)?;
    abort_on_panic();
    // The lock decides which of several daemons started at the same moment
    // gets to be the daemon. Every loser must leave before touching the
    // socket file: unlinking a socket the winner just bound is how you end up
    // with two daemons serving two different sets of sessions (DM2).
    let Some(lock) = lifecycle::try_lock(&dirs, foreground)? else {
        return Ok(());
    };
    lifecycle::move_legacy_runtime(&dirs);
    let probation = match probation::enter(&dirs) {
        probation::Verdict::Serve(probation) => probation,
        probation::Verdict::RollBack(good) => {
            tracing::error!(fallback = %good.display(), "this binary failed {} starts in a row", probation::TRIES);
            drop(lock);
            let bad = std::env::current_exe().map(|exe| exe.display().to_string()).unwrap_or_default();
            let error = std::process::Command::new(&good)
                .args(std::env::args_os().skip(1))
                .env(probation::ROLLED_BACK, bad)
                .exec();
            return Err(error);
        }
    };
    let listener = lifecycle::bind(&dirs, &lock)?;
    // After `bind`: the helper's first act is to connect.
    let (daemon, leaving) = Daemon::assemble(dirs, tray, Box::new(SystemAddresses));
    let hub = daemon.hub.clone();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), run = %hub.run, socket = %hub.dirs.socket().display(), "listening");
    std::thread::Builder::new().name("accept".into()).spawn(move || server::listen(listener, hub))?;
    let probation = Arc::new(probation);
    let proving = probation.clone();
    std::thread::Builder::new().name("probation".into()).spawn(move || {
        std::thread::sleep(probation::PROVEN_AFTER);
        proving.passed();
    })?;
    let upgraded = Arc::new(AtomicBool::new(false));
    if foreground {
        let (hub, upgraded) = (daemon.hub.clone(), upgraded.clone());
        let installed = std::env::current_exe()?;
        let me = probation::identity(&installed);
        std::thread::Builder::new().name("upgrade".into()).spawn(move || {
            loop {
                std::thread::sleep(UPGRADE_LOOK);
                let now = probation::identity(&installed);
                if now.is_some() && now != me {
                    tracing::info!(
                        "the installed binary changed: leaving for the new one, sessions stay with their holders"
                    );
                    upgraded.store(true, Ordering::Release);
                    hub.leave();
                    return;
                }
            }
        })?;
    }
    let _ = leaving.recv();
    daemon.close();
    probation.left_in_order();
    // The lock goes with the process; nothing after this needs it.
    std::process::exit(if upgraded.load(Ordering::Acquire) { UPGRADE_EXIT } else { 0 })
}

/// The same daemon inside the calling process, without detaching and without
/// the lock, on the socket of `dirs` — for tests, which each get their own
/// (DM7). Leaving closes everything the daemon owns but does not end the
/// process: the test runner is not the daemon's to end.
pub fn run_in_process(dirs: Dirs) -> std::io::Result<InProcess> {
    run_in_process_with(dirs, Box::new(SystemAddresses))
}

/// As `run_in_process`, with the interfaces' addresses coming from
/// `addresses` instead of the kernel: a test makes an interface appear.
pub fn run_in_process_with(dirs: Dirs, addresses: Box<dyn AddressSource>) -> std::io::Result<InProcess> {
    dirs.ensure_runtime()?;
    let _ = std::fs::remove_file(dirs.socket());
    let listener = std::os::unix::net::UnixListener::bind(dirs.socket())?;
    let (daemon, leaving) = Daemon::assemble(dirs, None, addresses);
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
    Ok(InProcess { hub, left, crashed: false })
}

/// A daemon running inside a test, and what the test may look at of it.
pub struct InProcess {
    hub: Arc<Hub>,
    left: Arc<AtomicBool>,
    crashed: bool,
}

impl Drop for InProcess {
    fn drop(&mut self) {
        if !self.crashed {
            self.hub.each_live(|session| session.kill());
        }
    }
}

impl InProcess {
    /// Goes the way a daemon that dies goes: its holders are let go, not
    /// ended, and the next daemon on the same folders adopts them.
    pub fn crash(mut self) {
        self.hub.each_live(|session| session.abandon());
        self.crashed = true;
    }

    /// The list, as a window that asked for it would see it.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        self.hub.snapshot()
    }

    pub fn has_session(&self, id: SessionId) -> bool {
        self.hub.find(id).is_ok()
    }

    /// Writes `state.json` now rather than after the debounce.
    pub fn flush(&self) {
        self.hub.flush();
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
    pub fn remote_addrs(&self) -> Vec<std::net::SocketAddr> {
        self.hub.remote().bound()
    }

    /// The daemon's own certificate fingerprint, once the network is on.
    pub fn remote_fingerprint(&self) -> Option<String> {
        self.hub.remote().identity_fingerprint().map(|fp| fp.to_string())
    }

    /// Asks the network side to look at the interfaces now rather than at
    /// its next five-second look.
    pub fn poke_remote(&self) {
        self.hub.remote().poke();
    }
}

/// Everything that lives as long as the daemon, in one place: the hub, the
/// watch on `daemon.json` and the listener for agent hooks. Dropped nowhere
/// by accident, and closed in one order.
struct Daemon {
    hub: Arc<Hub>,
    _config: DaemonConfigFile,
    hooks: Option<molf_agents::ListenerHandle>,
    socket: Option<(u64, u64)>,
    /// Claude Code's plugin's way in (D200). Without it there is no chat
    /// view, and nothing else is the worse for it.
    chat: Option<chat_link::ChatListener>,
}

fn identity(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
}

impl Daemon {
    /// The daemon's parts, and the channel on which the hub says it is time
    /// to leave.
    fn assemble(dirs: Dirs, tray: Option<StartTray>, addresses: Box<dyn AddressSource>) -> (Self, Receiver<()>) {
        let socket = identity(&dirs.socket());
        let config = settings::open(&dirs);
        // The shim and the hook socket before any session: a pty started without
        // them would run an agent nobody hears from (DM15).
        let agents = Arc::new(std::sync::Mutex::new(Vec::new()));
        adapters::install(&dirs, agents.clone(), |_| {});
        let launcher = Launcher::install(&dirs);
        let (leave, leaving) = channel();
        let hub =
            Hub::new(dirs, config.config(), launcher, tray::Tray::new(tray), leave, addresses, config.file(), agents);
        config.attach(&hub);
        let hooks = adapters::listen(&hub);
        let chat = chat_link::listen(&hub).map_err(|error| tracing::warn!("chat view unavailable: {error}")).ok();
        hub.remote().start();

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
        (Self { hub, _config: config, hooks, socket, chat }, leaving)
    }

    /// The socket first, so that nobody new arrives; then the hooks, whose
    /// listener is taken out of the hub's reach before it is stopped; then
    /// what is still to be written, to disk and to the clients.
    fn close(self) {
        let path = self.hub.dirs.socket();
        if self.socket.is_some() && identity(&path) == self.socket {
            let _ = std::fs::remove_file(path);
        }
        self.hub.remote().stop();
        if let Some(hooks) = self.hooks {
            hooks.shutdown();
        }
        drop(self.chat);
        self.hub.flush();
        self.hub.drain_outboxes();
        tracing::info!("leaving");
    }
}

/// A panic anywhere ends the daemon. Unwinding would leave a poisoned lock
/// behind — every later call on it panics in turn — or a dead helper thread
/// such as the clock, and the result is a daemon that accepts connections
/// and serves none of them. Dying is the recovery that is designed: the next
/// window starts a new daemon, which brings every session back (DM13).
///
/// A hook rather than `panic = "abort"` in the profile: the window shares the
/// binary, and there a panic in one view need not take everything down.
fn abort_on_panic() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // The message and the place go to the daemon's log first.
        report(info);
        std::process::abort();
    }));
}
