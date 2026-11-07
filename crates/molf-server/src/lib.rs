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
mod desktop;
mod entry;
mod files;
mod hub;
mod launch;
mod lifecycle;
pub mod master;
mod names;
mod net;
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

/// What the daemon itself shows a person: only what the system's keyring
/// shows in its own windows, where molf has no say over the rest of the
/// sentence. Everything a client shows is a code the client words (L3);
/// the library has no catalogue, and the program that runs it hands these
/// in from its own.
#[derive(Debug, Clone)]
pub struct Words {
    /// What the keyring's own window calls the key of the output history.
    pub keyring_item: String,
    /// What it calls a keyring Unlock… has to create, when there is none.
    pub keyring_name: String,
}

/// Runs as the worker, under the master (`master.rs`): bind, take over the
/// holders a daemon before left, serve, and leave when the hub says so —
/// always with exit code 0, the one way out on purpose; a panic aborts,
/// and the master starts another worker. An error is what no other worker
/// would get past either — the socket refused, no `molf-hold` beside this
/// program — and the master is told so by `master::PERMANENT`.
///
/// `tray` starts the tray's process (TR2); `None` runs without one. `build`
/// is the build's identifier (D204), `masters` the master's, as it gave it
/// (`master::BUILD_FLAG`). `settle` runs before anyone is served: where the
/// environment is made the login shell's (D208).
pub fn worker(
    dirs: Dirs,
    tray: Option<StartTray>,
    build: &str,
    masters: Option<&str>,
    timing: Timing,
    words: Words,
    settle: impl FnOnce(),
) -> std::io::Result<()> {
    // First: a byte the master writes while this worker is still starting
    // waits in the pipe, and is read now and kept for when there is a hub
    // to carry it out (D312). Nothing else is listened to — no signal, no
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
    // The keyring is on that bus too (DM12b).
    let keys = molf_restore::keys::system(words.keyring_item, words.keyring_name, manager.bus());
    // Started over `ssh` — a window of another machine, a command typed
    // there — nobody sits at this screen to answer a password window, and
    // the window over there would wait for it for ever (assumption:
    // `SSH_CONNECTION` of the start says so, D337). Read before `settle`,
    // which drops every `SSH_*` with the rest of the start's environment.
    let unlock = if std::env::var_os("SSH_CONNECTION").is_some() { Unlock::Never } else { Unlock::AtDesktop };
    settle();
    // Beside this program and nowhere else (DM16): the holder is part of
    // the build, and a session must not run under another build's.
    let holder = std::env::current_exe().map(|exe| molf_hold::beside(&exe))?;
    if !holder.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no molf-hold beside this program: {}", holder.display()),
        ));
    }
    // A daemon killed in the middle of its wait for the keyring left its
    // marks: gone before a window can connect and read them.
    clear_keyring_wait(&dirs);
    // The master holds the lock, which is what makes replacing a socket
    // left behind safe here.
    let listener = lifecycle::bind(&dirs)?;
    // A logout or a shutdown sends `SIGTERM` to every process of the
    // session at once, this one with them: before it dies of it, the last
    // output goes to disk (DM12c). What it dies of is unchanged — the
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
    // (`molf --stop` with no daemon, DM4): it asks no keyring and brings
    // nothing back from disk, or it would start shells only to hang them
    // up. A stop that comes while sessions are being brought back ends the
    // bringing (DM12d), and so does a restart or a master gone: the next
    // worker brings back the rest — and a wait for the person at the
    // keyring's window ends rather than outlive the master's patience
    // (D337).
    let mut early = Vec::new();
    let go_on = || {
        while let Ok(word) = master.try_recv() {
            early.push(word);
        }
        !early.iter().any(|word| matches!(word, Word::Stop | Word::Restart | Word::Gone))
    };
    let parts = Assembly {
        dirs,
        holder,
        tray,
        desktop: Box::new(manager),
        addresses: Box::new(SystemAddresses),
        timing,
        keys: Some(keys),
        unlock,
    };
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
        // The one way a daemon stops (DM4, D319): every client hears
        // `ShuttingDown` first, and every holder `HANGUP`.
        Word::Stop => {
            tracing::info!("shutting down: asked to leave");
            hub.shutdown()
        }
        // A window of another build replaces this daemon with its own, and
        // the sessions stay (DM19, DM20).
        Word::Restart => {
            tracing::info!("restarting: asked to leave for another build");
            hub.restart()
        }
        // Killed on its own, the master took the lock with it, and nobody
        // would start a worker after this one. This worker does not keep
        // the sessions without a master: it leaves them to a daemon it
        // starts, as a restart leaves them (D312).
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
    run_in_process_keeping(dirs, holder, addresses, timing, None)
}

/// As `run_in_process_with`, with `keys` as the keyring output history's
/// key lives in (`molf_restore::keys::testing`); `None` keeps no output and
/// says nothing of a keyring.
pub fn run_in_process_keeping(
    dirs: Dirs,
    holder: PathBuf,
    addresses: Box<dyn AddressSource>,
    timing: Timing,
    keys: Option<Arc<dyn molf_restore::KeyStore>>,
) -> std::io::Result<InProcess> {
    run_in_process_unlocking(dirs, holder, addresses, timing, keys, Unlock::Never)
}

/// As `run_in_process_keeping`, with the start's password window as
/// `unlock` says: a test has no desktop, so `Always` stands for one.
pub fn run_in_process_unlocking(
    dirs: Dirs,
    holder: PathBuf,
    addresses: Box<dyn AddressSource>,
    timing: Timing,
    keys: Option<Arc<dyn molf_restore::KeyStore>>,
    unlock: Unlock,
) -> std::io::Result<InProcess> {
    dirs.ensure_runtime()?;
    clear_keyring_wait(&dirs);
    let _ = std::fs::remove_file(dirs.socket());
    let listener = molf_platform::socket::UnixListener::bind(dirs.socket())?;
    // No desktop but the test's window: the person's own session is not
    // the test's (D321).
    let parts =
        Assembly { dirs, holder, tray: None, desktop: Box::new(desktop::NoDesktop), addresses, timing, keys, unlock };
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

    /// Stops as the master's `S` stops a worker (DM4): a test's daemon has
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

/// What a daemon is assembled from.
struct Assembly {
    dirs: Dirs,
    holder: PathBuf,
    tray: Option<StartTray>,
    desktop: Box<dyn desktop::DesktopSource>,
    addresses: Box<dyn AddressSource>,
    timing: Timing,
    keys: Option<Arc<dyn molf_restore::KeyStore>>,
    unlock: Unlock,
}

/// Whether the start shows the keyring's password window itself when the
/// keyring is locked (D337).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlock {
    /// Nobody at this screen: started over `ssh`, or a test.
    Never,
    /// Where this host has a desktop: someone is there to answer.
    AtDesktop,
    /// A test's stand-in for a desktop, which a test daemon has none of.
    Always,
}

/// The marks of a wait for the keyring: the daemon's, and the window's
/// word to go on without history.
fn clear_keyring_wait(dirs: &Dirs) {
    let _ = std::fs::remove_file(dirs.keyring_wait());
    let _ = std::fs::remove_file(dirs.keyring_skip());
}

/// While the start waits on the person, a window still connecting says so
/// (`Dirs::keyring_wait`); gone with the wait, whichever way it ends, and
/// with it the window's word to skip it.
struct Waiting(Dirs);

impl Waiting {
    fn new(dirs: &Dirs) -> Self {
        if let Err(error) = std::fs::write(dirs.keyring_wait(), b"") {
            tracing::debug!("the wait for the keyring is not marked: {error}");
        }
        Self(dirs.clone())
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        clear_keyring_wait(&self.0);
    }
}

impl Daemon {
    /// The daemon's parts, and the channel on which the hub says it is time
    /// to leave. `go_on` says whether sessions on disk are brought back:
    /// asked first — a daemon started only to stop asks no keyring — and
    /// before each session. `born` hears of the hub as soon as there is one.
    fn assemble(
        parts: Assembly,
        mut go_on: impl FnMut() -> bool,
        born: impl FnOnce(&Arc<Hub>),
    ) -> (Self, Receiver<()>) {
        let Assembly { dirs, holder, tray, desktop, addresses, timing, keys, unlock } = parts;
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
            keys,
        });
        born(&hub);
        config.attach(&hub);
        // Before the first client: a window that comes sees the sessions
        // that were there before — the living ones first, then the ones on
        // disk no holder kept (DM12d). The disk is read before anything is
        // written to it; the keyring is asked at once and waited for only
        // where there is output to open, while the holders are taken over.
        let started = std::time::Instant::now();
        let on_disk = hub.keeping().scan();
        let restoring = go_on();
        if restoring {
            hub.keeping().start();
        }
        let adoption = hub.adopt_holders();
        if restoring {
            let candidates = hub.restorable(on_disk, &adoption);
            let left = hub.timing.keyring_wait.saturating_sub(started.elapsed());
            let mut keys = hub.keeping().keys_for(&candidates, left);
            // A keyring that is there and locked is unlocked at every start,
            // as Chromium's key provider does: without it nothing is written
            // down (D337). Locked over output on disk: rather than bring the
            // sessions back without it — and seal it over on the first key —
            // the start waits for the person's answer (DM12b). With nothing
            // to open it does not wait, and the window comes only if the
            // first answer is "locked". Output on disk and no answer within
            // the wait: no window of ours — answered, it would seal the new
            // screen over the old output; Unlock… stays the person's.
            let ask = match unlock {
                Unlock::Never => false,
                // A Mac's daemon always runs in the person's session; its
                // service manager names no desktop.
                Unlock::AtDesktop => cfg!(target_os = "macos") || hub.launcher().desktop().is_some(),
                Unlock::Always => true,
            };
            let sealed = candidates.iter().any(molf_restore::OnDisk::has_output);
            if keys.is_none() && ask && hub.keeping().locked_over(&candidates) {
                tracing::info!("the keyring is locked over sessions' output; its password window is shown");
                let _waiting = Waiting::new(&hub.dirs);
                keys = hub.keeping().unlock_at_start(&hub.dirs.keyring_skip(), &mut go_on);
            } else if ask && !sealed {
                hub.keeping().unlock_when_locked();
            }
            let bare = hub.restore_sessions(candidates, keys.as_ref(), &mut go_on);
            if bare > 0 && keys.is_none() {
                hub.keeping().came_back_bare();
            }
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
fn abort_on_panic() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // The message and the place go to the daemon's log first.
        report(info);
        std::process::abort();
    }));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use molf_restore::{
        Key, Output, Record, Store,
        keys::testing::{Answer, MemoryKeys},
    };

    use super::*;

    /// A worker whose master said "stop" before it was assembled — `molf
    /// --stop` with no daemon (DM4) — asks no keyring and starts no shell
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
        let keys = Arc::new(MemoryKeys::new(Answer::Holds(key)));
        let parts = Assembly {
            dirs,
            holder: molf_hold::built_for_tests(),
            tray: None,
            desktop: Box::new(desktop::NoDesktop),
            addresses: Box::new(SystemAddresses),
            timing: Timing::default(),
            keys: Some(keys.clone()),
            unlock: Unlock::Always,
        };
        let (daemon, _leaving) = Daemon::assemble(parts, || false, |_| {});
        assert!(daemon.hub.snapshot().is_empty(), "nothing brought back");
        assert_eq!(keys.looks(), 0, "the keyring was asked");
        daemon.close();
        assert_eq!(std::fs::read(store.dir(0x77).join("output.bin")).unwrap(), sealed, "the disk as it was");
        assert!(store.dir(0x77).join("record.json").is_file());
    }
}
