//! The daemon: it keeps the engine and the list of sessions, whose ptys
//! their holders own, and it outlives every window that shows them.
//!
//! The window comes to it and goes; the work goes on. Nothing here knows GPUI
//! or a layout, and nothing here produces a sentence a person reads: what
//! crosses the wire is codes and data.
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
mod desktop;
mod entry;
mod files;
mod hub;
mod launch;
mod lifecycle;
pub mod master;
mod names;
mod net;
mod pictures;
mod presence;
mod pump;
mod registry;
mod restore;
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

/// Runs as the worker, under the master (`master.rs`): bind, take over the
/// holders a daemon before left, serve, and leave when the hub says so —
/// always with exit code 0, the one way out on purpose; a panic aborts,
/// and the master starts another worker. An error is what no other worker
/// would get past either — the socket refused, no `molf-hold` beside this
/// program — and the master is told so by `master::PERMANENT`.
///
/// `tray` starts the tray's process; `None` runs without one. `build`
/// is the build's identifier, `masters` the master's, as it gave it
/// (`master::BUILD_FLAG`). `settle` runs before anyone is served: where the
/// environment is made the login shell's.
pub fn worker(
    dirs: Dirs,
    tray: Option<StartTray>,
    build: &str,
    masters: Option<&str>,
    timing: Timing,
    settle: impl FnOnce(),
) -> std::io::Result<()> {
    // First: a byte the master writes while this worker is still starting
    // waits in the pipe, and is read now and kept for when there is a hub
    // to carry it out. Nothing else is listened to — no signal, no
    // event — so the master is the one way in.
    let master = hear_master();
    abort_on_panic();
    // A master of another build started this program: its file was
    // replaced under it. The sessions are this build's to show only through
    // a daemon of this build, master and worker alike; the master leaves on
    // this exit, and the daemon started here takes the lock after it.
    if let Some(masters) = masters.filter(|masters| *masters != build) {
        tracing::warn!(build, masters, "this worker is of another build than its master; handing over");
        start_next_daemon(&dirs);
        std::process::exit(0);
    }
    molf_platform::process::raise_file_limit();
    // The ConPTY is chosen from the environment the daemon was started
    // with, where `MOLF_CONPTY` is; after the log took stderr, so the
    // choice is in it.
    molf_session::choose_conpty();
    // Before `settle`: the environment the daemon was started with names
    // the user's session bus; the login shell's does not.
    let manager = desktop::ManagerDesktop::from_start();
    settle();
    // Beside this program and nowhere else: the holder is part of
    // the build, and a session must not run under another build's.
    let holder = std::env::current_exe().map(|exe| molf_hold::beside(&exe))?;
    if !holder.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no molf-hold beside this program: {}", holder.display()),
        ));
    }
    // The master holds the lock, which is what makes replacing a socket
    // left behind safe here.
    let listener = lifecycle::bind(&dirs)?;
    // A logout or a shutdown sends `SIGTERM` to every process of the
    // session at once, this one with them: before it dies of it, the last
    // output goes to disk. What it dies of is unchanged — the
    // master reads it as before. Heard from here on, before the slow part
    // of the start: a signal while sessions are brought back still writes
    // what was marked, once there is a hub to ask.
    let hub_slot: Arc<std::sync::OnceLock<std::sync::Weak<Hub>>> = Arc::default();
    let dying = hub_slot.clone();
    let hooked = molf_platform::process::before_dying_of_sigterm(move || {
        if let Some(hub) = dying.get().and_then(std::sync::Weak::upgrade) {
            tracing::info!("SIGTERM: the sessions' last output is written first");
            hub.keeping().before_dying();
        }
    });
    if let Err(error) = hooked {
        tracing::warn!("SIGTERM is not heard; the last output may be older: {error}");
    }
    // A worker whose master already said to stop was started only to stop
    // (`molf --stop` with no daemon): it brings nothing back from
    // disk, or it would start shells only to hang them up. A stop that
    // comes while sessions are being brought back ends the bringing,
    // and so does a restart or a master gone: the next worker
    // brings back the rest.
    let mut early = Vec::new();
    let go_on = || {
        while let Ok(word) = master.try_recv() {
            early.push(word);
        }
        !early.iter().any(|word| matches!(word, Word::Stop | Word::Restart | Word::Gone))
    };
    let parts =
        Assembly { dirs, holder, tray, desktop: Box::new(manager), addresses: Box::new(SystemAddresses), timing };
    let (daemon, leaving) = Daemon::assemble(parts, go_on, |hub| {
        let _ = hub_slot.set(Arc::downgrade(hub));
    });
    let hand_over = Arc::new(AtomicBool::new(false));
    // What came while the hub was being assembled is done before the first
    // client: a stop asked in the pause after a crash ends the sessions
    // this worker has just taken over, and nobody is served in between.
    let mut said = false;
    for word in early {
        said |= obey(word, &daemon.hub, &hand_over);
    }
    while let Ok(word) = master.try_recv() {
        said |= obey(word, &daemon.hub, &hand_over);
    }
    let (hub, handing) = (daemon.hub.clone(), hand_over.clone());
    std::thread::Builder::new().name("master".into()).spawn(move || {
        while let Ok(word) = master.recv() {
            obey(word, &hub, &handing);
        }
    })?;
    if !said {
        let hub = daemon.hub.clone();
        tracing::info!(build, run = %hub.run, socket = %hub.dirs.socket().display(), "listening");
        std::thread::Builder::new().name("accept".into()).spawn(move || server::listen(listener, hub))?;
    }
    let _ = leaving.recv();
    let dirs = daemon.hub.dirs.clone();
    daemon.close();
    if hand_over.load(Ordering::Acquire) {
        start_next_daemon(&dirs);
    }
    std::process::exit(0)
}

/// What the master says, a byte at a time in the worker's standard input.
enum Word {
    Stop,
    Restart,
    /// Its end of the pipe closed: the master is gone.
    Gone,
}

/// Reads the master's words on a thread of its own, with a blocking read:
/// the end of the pipe reads as 0 on every system, where a `poll` without
/// reading did not on macOS.
fn hear_master() -> Receiver<Word> {
    let (said, heard) = channel();
    let reading = std::thread::Builder::new().name("stdin".into()).spawn(move || {
        use std::io::Read as _;
        let mut input = std::io::stdin().lock();
        let mut bytes = [0u8; 16];
        loop {
            let read = match input.read(&mut bytes) {
                Ok(0) => 0,
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    tracing::warn!("the master's pipe: {error}");
                    0
                }
            };
            if read == 0 {
                let _ = said.send(Word::Gone);
                return;
            }
            for byte in &bytes[..read] {
                let word = match *byte {
                    master::STOP => Word::Stop,
                    master::RESTART => Word::Restart,
                    other => {
                        tracing::warn!(byte = other, "the master said something unknown");
                        continue;
                    }
                };
                if said.send(word).is_err() {
                    return;
                }
            }
        }
    });
    if let Err(error) = reading {
        tracing::error!("the master cannot be heard: {error}");
    }
    heard
}

/// Carries a word out; whether it started the end of this worker.
fn obey(word: Word, hub: &Arc<Hub>, hand_over: &AtomicBool) -> bool {
    match word {
        // The one way a daemon stops: every client hears
        // `ShuttingDown` first, and every holder `HANGUP`.
        Word::Stop => {
            tracing::info!("shutting down: asked to leave");
            hub.shutdown()
        }
        // A window of another build replaces this daemon with its own, and
        // the sessions stay.
        Word::Restart => {
            tracing::info!("restarting: asked to leave for another build");
            hub.restart()
        }
        // Killed on its own, the master took the lock with it, and nobody
        // would start a worker after this one. This worker does not keep
        // the sessions without a master: it leaves them to a daemon it
        // starts, as a restart leaves them.
        Word::Gone => {
            tracing::warn!("the master is gone; handing the sessions to a new daemon");
            let leaving = hub.restart();
            if leaving {
                hand_over.store(true, Ordering::Release);
            }
            leaving
        }
    }
}

/// A new daemon — master and worker — of this program, on these
/// directories, for the sessions this worker leaves. Its master waits a
/// moment for the lock (`master::LOCK_WAIT`): the one before may not have
/// let it go yet. A clients' own start may race it; the lock picks one.
fn start_next_daemon(dirs: &Dirs) {
    let mut args = vec!["daemon".to_string()];
    args.extend(dirs.as_args());
    let started = master::own_exe().and_then(|exe| {
        #[cfg(unix)]
        {
            // `process::spawn_daemon`, with the program's own name for `ps`.
            let mut command = master::own_command(&exe);
            command.args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
            command.spawn().and_then(|mut child| child.wait()).map(drop)
        }
        #[cfg(windows)]
        molf_platform::process::spawn_daemon(&exe, &args)
    });
    match started {
        Ok(()) => tracing::info!("the next daemon is on its way"),
        Err(error) => tracing::error!("the next daemon was not started: {error}"),
    }
}

/// The same daemon inside the calling process, without detaching and without
/// the lock, on the socket of `dirs` — for tests, which each get their own.
/// Leaving closes everything the daemon owns but does not end the process:
/// the test runner is not the daemon's to end.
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
    // No desktop but the test's window: the person's own session is not
    // the test's.
    let parts = Assembly { dirs, holder, tray: None, desktop: Box::new(desktop::NoDesktop), addresses, timing };
    let (daemon, leaving) = Daemon::assemble(parts, || true, |_| {});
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

    /// Whether every holder has been told of its session as it is now
    /// (`Hub::noted`): what a crash from here on leaves the next daemon.
    pub fn noted(&self) -> bool {
        self.hub.noted()
    }

    /// Stops as the master's `S` stops a worker: a test's daemon has
    /// no master to ask.
    pub fn stop(&self) {
        self.hub.shutdown();
    }

    /// Leaves for another daemon, the sessions kept (`Hub::restart`).
    pub fn restart(&self) {
        self.hub.restart();
    }

    /// Every session marked since its last write, written to disk now.
    pub fn flush_sessions(&self) {
        self.hub.keeping().flush();
    }

    /// Ends as a `SIGTERM` from a logout ends a worker — the same hook,
    /// then death: the sessions left in their holders' hands, nothing said.
    pub fn terminated(&self) {
        self.hub.keeping().before_dying();
        self.hub.abandon_all();
    }

    /// What output history's state says, as every window hears it.
    pub fn conditions(&self) -> Vec<molf_proto::Condition> {
        self.hub.conditions()
    }

    /// Whether the daemon has decided to leave and closed what it owns.
    pub fn has_left(&self) -> bool {
        self.left.load(Ordering::Acquire)
    }

    /// The addresses the daemon listens on for phones right now.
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

/// What a daemon is assembled from.
struct Assembly {
    dirs: Dirs,
    holder: PathBuf,
    tray: Option<StartTray>,
    desktop: Box<dyn desktop::DesktopSource>,
    addresses: Box<dyn AddressSource>,
    timing: Timing,
}

impl Daemon {
    /// The daemon's parts, and the channel on which the hub says it is time
    /// to leave. `go_on` says whether sessions on disk are brought back:
    /// asked first — a daemon started only to stop makes no key — and
    /// before each session. `born` hears of the hub as soon as there is one.
    fn assemble(
        parts: Assembly,
        mut go_on: impl FnMut() -> bool,
        born: impl FnOnce(&Arc<Hub>),
    ) -> (Self, Receiver<()>) {
        let Assembly { dirs, holder, tray, desktop, addresses, timing } = parts;
        let config = settings::open(&dirs);
        let launcher = Launcher::install(&dirs, holder, desktop);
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
        });
        born(&hub);
        config.attach(&hub);
        // Before the first client: a window that comes sees the sessions
        // that were there before — the living ones first, then the ones on
        // disk no holder kept. The disk is read before anything is
        // written to it, and the key before a session is opened.
        let on_disk = hub.keeping().scan();
        let restoring = go_on();
        let key = if restoring { hub.keeping().start(&on_disk) } else { None };
        let adoption = hub.adopt_holders();
        if restoring {
            let candidates = hub.restorable(on_disk, &adoption);
            hub.restore_sessions(candidates, key.as_ref(), &mut go_on);
        }
        hub.publish_history();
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
    /// be written to the clients, and only then the network — whose stop
    /// closes the phones' connections whatever is queued on them, and a
    /// phone then missed `Restarting` or `ShuttingDown`. A phone that comes
    /// meanwhile is refused: the registry is already leaving.
    fn close(self) {
        let _ = std::fs::remove_file(self.hub.dirs.socket());
        self.hub.drain_outboxes();
        self.hub.net().stop();
        // What a stop or a restart left marked is written before the
        // process ends.
        self.hub.keeping().close();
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
///
/// The hook runs before anything unwinds, `catch_unwind` or not, so a panic
/// that is meant to be lived through has to be told to it: the few places
/// that run a decoder or an encoder over bytes a program chose do it inside
/// `molf_session::contained`, and those alone are let unwind.
fn abort_on_panic() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // The message and the place go to the daemon's log first.
        report(info);
        if !molf_session::panic_is_contained() {
            std::process::abort();
        }
    }));
}

#[cfg(test)]
mod tests {
    use molf_restore::{Key, Output, Record, Store};

    use super::*;

    /// A worker whose master said "stop" before it was assembled — `molf
    /// --stop` with no daemon — makes no key and starts no shell
    /// for what is on disk: it would start them only to hang them up. The
    /// disk is left as it was, for the next start.
    #[test]
    fn a_daemon_started_only_to_stop_brings_nothing_back() {
        let temp = tempfile::Builder::new().prefix("molf-s").tempdir_in(std::env::temp_dir()).unwrap();
        let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
        let store = Store::in_state_dir(&dirs.state);
        let key = Key::from_bytes(&[3; 32]).unwrap();
        store.write_record(&Record { cwd: Some(std::env::temp_dir()), ..Record::new(0x77) }).unwrap();
        store.write_output(0x77, &key, &Output { history: b"kept\r\n".to_vec(), ..Output::default() }).unwrap();
        let sealed = std::fs::read(store.dir(0x77).join("output.bin")).unwrap();
        let parts = Assembly {
            dirs,
            holder: molf_hold::built_for_tests(),
            tray: None,
            desktop: Box::new(desktop::NoDesktop),
            addresses: Box::new(SystemAddresses),
            timing: Timing::default(),
        };
        let (daemon, _leaving) = Daemon::assemble(parts, || false, |_| {});
        assert!(daemon.hub.snapshot().is_empty(), "nothing brought back");
        assert!(!store.root().join("key").exists(), "a key was made");
        daemon.close();
        assert_eq!(std::fs::read(store.dir(0x77).join("output.bin")).unwrap(), sealed, "the disk as it was");
        assert!(store.dir(0x77).join("record.json").is_file());
    }

    /// Says the child got past its contained panic.
    const SURVIVED: &str = "molf: the contained panic was lived through";
    /// Set by the test below for its child only: a run of every ignored
    /// test (`-- --ignored`, for the benchmarks) does not abort on it.
    const HOOK_CHILD: &str = "MOLF_TEST_HOOK_CHILD";

    /// The child of the test below, in a process of its own: the hook is
    /// the whole process's, and a test beside this one that fails would be
    /// an abort of them all.
    #[test]
    #[ignore = "run by the_daemons_hook_spares_a_contained_panic_and_no_other"]
    fn panicking_under_the_daemons_hook() {
        if std::env::var_os(HOOK_CHILD).is_none() {
            return;
        }
        abort_on_panic();
        assert_eq!(molf_session::contained(|| -> u8 { panic!("contained") }), None);
        println!("{SURVIVED}");
        panic!("not contained");
    }

    /// With the daemon's hook in place a panic inside `contained` is caught
    /// and the process goes on — a bare `catch_unwind` there never got to
    /// catch anything — and the next panic, outside it, is still the
    /// process's end, and not an exit a master would take for one on
    /// purpose.
    #[test]
    fn the_daemons_hook_spares_a_contained_panic_and_no_other() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tests::panicking_under_the_daemons_hook", "--nocapture"])
            .env(HOOK_CHILD, "1")
            .stderr(std::process::Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&child.stdout);
        assert!(said.contains(SURVIVED), "the contained panic ended the process: {said}");
        #[cfg(unix)]
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&child.status), Some(libc::SIGABRT), "{child:?}");
        // The harness would have left with 101 for a test that only failed.
        assert!(!child.status.success() && child.status.code() != Some(101), "{:?}", child.status);
    }
}
