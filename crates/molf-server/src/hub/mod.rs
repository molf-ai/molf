//! The one place that changes the sessions and tells every client it changed
//! (DM6, S3): where the daemon's parts meet the ptys, the clock and the locks.
//!
//! The pieces that can stand alone do, and are mostly pure: the list and its
//! clients in `registry`, the seat in `seat`, where a session is in `cwd`,
//! what its agent does in `agent`, the phone's network in `net`. What is left
//! here is the code that has to hold more than one of them at once, and it is
//! split by what it is about — each file an `impl Hub` with the fields it
//! reads named below:
//!
//! - `sessions` — what clients ask of a session: start, end, rename, size,
//!   colours (`launcher`);
//! - `events` — what a pty says on its own: output, title, folder, exit, and
//!   the look at the foreground processes (`proc_poll_armed`);
//! - `agents` — what agents report about themselves;
//! - `holders` — the notes the holders keep, a restart, and taking the
//!   holders over at the start;
//! - `restored` — sessions brought back from disk (`keeping`);
//! - `clients` — connections, subscriptions and the GUI seat;
//! - `presence` — which client notifies (`presence`);
//! - `settings` — `daemon.json` as the daemon reads and serves it (`config`,
//!   `settings`, `tray`, `machine`);
//! - `net` — the glue between the phone's network and the list of clients
//!   (`net`);
//! - this file — the struct, the screens' and the history's wake-ups
//!   (`pump`, `compress`), and the daemon's end.
//!
//! One type and not five: every one of these parts takes the `registry` lock
//! and most also take an entry's `meta`, and one type is what keeps one lock
//! order in one place. Lock order is `registry` then an entry's `meta`, never
//! the other way round; and `registry` then `config`, which is written under
//! it so that a subscriber's snapshot and every change after it agree (D259).

mod agents;
mod clients;
pub use clients::Taken;
mod events;
mod holders;
mod net;
mod presence;
mod restored;
mod sessions;
mod settings;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, RwLock, Weak, atomic::AtomicBool, mpsc::Sender},
    time::{Duration, Instant},
};

use molf_platform::Dirs;
use molf_proto::Update;
use molf_settings::DaemonSettings;

use crate::{
    clock::Clock,
    entry::Entry,
    launch::Launcher,
    net::{Net, listen::AddressSource},
    registry::Registry,
    settings::SettingsFile,
    signal::Signal,
    timing::Timing,
    tray::Tray,
};

/// How long a stop waits for ptys to end after SIGHUP before leaving.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// How long leaving waits for connections to write what is queued for them.
const DRAIN_WAIT: Duration = Duration::from_secs(1);

pub struct Hub {
    pub dirs: Dirs,
    /// Names this start of the daemon (PR2).
    pub run: String,
    pub started: Instant,
    /// The waits a test shortens (`timing`).
    pub timing: Timing,
    clock: Clock,
    /// Tells whoever owns the daemon that it is time to go.
    leaving: Sender<()>,
    /// The list and its clients, under one lock (`registry.rs`).
    registry: Mutex<Registry>,
    /// The screens' pump and the history's compressor wait on these.
    pump: Signal,
    compress: Signal,

    // sessions
    /// How sessions are started: what a window's hello tells it (D208).
    launcher: Launcher,

    // events
    /// Whether a look at the foreground processes is already scheduled.
    proc_poll_armed: AtomicBool,

    // presence
    /// Which client is the one to notify (D300).
    presence: Mutex<crate::presence::Presence>,

    // settings
    /// What every hello says of this machine (spec/remote.md RM7).
    machine: molf_proto::Machine,
    /// `daemon.json` as last read: what the daemon reads it as is the
    /// settings crate's type itself (D227).
    config: RwLock<DaemonSettings>,
    /// `daemon.json`, which the settings window reads and edits through
    /// the daemon (C13).
    settings: Arc<SettingsFile>,
    tray: Arc<Tray>,

    // net
    /// The phone's network (MB5): listeners, devices, pairing.
    net: Arc<Net>,

    // files
    /// Where files sent into sessions land (D315).
    files: crate::files::Folder,
    /// The threads pictures are made into PNG on, for every session.
    encoders: crate::pictures::Encoders,

    // input
    /// The last input taken from each typist (D361, `clients.rs`).
    typists: Mutex<HashMap<u64, Arc<clients::Taken>>>,

    // restore
    /// Sessions on disk, to come back after a reboot (`restore.rs`).
    keeping: crate::restore::Keeping,
}

/// Everything the daemon's parts are, handed to [`Hub::new`] once, by
/// `Daemon::assemble` (and the hub's own tests).
pub struct Parts {
    pub dirs: Dirs,
    pub config: DaemonSettings,
    pub launcher: Launcher,
    pub tray: Arc<Tray>,
    pub leaving: Sender<()>,
    pub addresses: Box<dyn AddressSource>,
    pub settings: Arc<SettingsFile>,
    pub timing: Timing,
}

impl Hub {
    pub fn new(parts: Parts) -> Arc<Self> {
        let Parts { dirs, config, launcher, tray, leaving, addresses, settings, timing } = parts;
        let clock = Clock::start();
        Arc::new_cyclic(|hub: &Weak<Hub>| {
            let net = Arc::new(Net::new(hub.clone(), &dirs, addresses));
            let keeping = crate::restore::Keeping::new(&dirs.state, &config, hub.clone(), timing);
            let files = crate::files::Folder::new(dirs.files_dir());
            files.recover();
            files.sweep(std::time::SystemTime::now());
            Self {
                files,
                encoders: Default::default(),
                net,
                keeping,
                run: new_run_id(),
                started: Instant::now(),
                timing,
                machine: molf_client::machine::local(&dirs),
                clock,
                launcher,
                registry: Mutex::new(Registry::new()),
                typists: Mutex::new(HashMap::new()),
                config: RwLock::new(config),
                pump: Signal::default(),
                compress: Signal::default(),
                proc_poll_armed: AtomicBool::new(false),
                presence: Mutex::new(Default::default()),
                leaving,
                tray,
                dirs,
                settings,
            }
        })
    }

    /// The few threads the daemon encodes pictures on (D363).
    pub fn encoders(&self) -> &crate::pictures::Encoders {
        &self.encoders
    }

    pub fn files(&self) -> &crate::files::Folder {
        &self.files
    }

    pub fn keeping(&self) -> &crate::restore::Keeping {
        &self.keeping
    }

    /// Every condition the daemon says now (D330).
    pub fn conditions(&self) -> Vec<molf_proto::Condition> {
        self.registry.lock().unwrap().conditions()
    }

    /// What output history's state means now, to every subscriber when it
    /// changed (D330).
    pub fn publish_history(&self) {
        let conditions = self.keeping.conditions();
        let mut registry = self.registry.lock().unwrap();
        if registry.set_history_conditions(conditions) {
            let conditions = Some(registry.conditions());
            registry.tell_changed(&molf_proto::StateChange { conditions, ..Default::default() });
        }
    }

    /// Runs `job` on the clock's thread after `delay`.
    pub fn after(&self, delay: Duration, job: impl FnOnce() + Send + 'static) {
        self.clock.after(delay, job);
    }

    pub fn broadcast(&self, update: Update) {
        self.registry.lock().unwrap().broadcast(update);
    }

    pub fn send_to(&self, client: u64, update: Update) {
        self.registry.lock().unwrap().send_to(client, update);
    }

    /// Tells every window about one session.
    fn changed(&self, entry: &Entry) {
        let registry = self.registry.lock().unwrap();
        if registry.contains(entry.id) {
            registry.broadcast(Update::SessionChanged { session: entry.info() });
        }
    }

    // ------------------------------------------------------------ the pump

    pub fn request_pump(&self) {
        self.pump.raise();
    }

    /// Blocks until some session has something new to show, or until
    /// `due`, when a picture held back by its pace is.
    pub fn wait_for_pump(&self, due: Option<Instant>) {
        self.pump.wait(due);
    }

    /// The session printed: its history may have grown, worth compressing
    /// once it holds still (DM11). Cheap on the output path: one atomic, and
    /// the compressor is woken only if it did not already know.
    pub fn touch_history(&self, entry: &Entry) {
        if entry.touch_history() {
            self.compress.raise();
        }
    }

    /// Pages of this session's history were read back: compress them again
    /// once it holds still, whatever the engine's token says.
    pub fn read_history(&self, entry: &Entry) {
        entry.mark_history_read();
        self.compress.raise();
    }

    pub fn wait_for_compress(&self, due: Option<Instant>) {
        self.compress.wait(due);
    }

    // ------------------------------------------------------------ the end

    /// Leaves when there is nothing to keep alive: no living pty and no
    /// client (DM3). Naturally exited sessions are already gone (DM10).
    /// Not while the network is on (MB11): a phone may come at any time,
    /// and there is no window to bring the daemon back for it.
    pub fn consider_idle_exit(self: &Arc<Self>) {
        let hub = Arc::downgrade(self);
        self.clock.after(Duration::from_secs(self.config().idle_exit_seconds), move || {
            let Some(hub) = hub.upgrade() else { return };
            if hub.config().net.enabled {
                return;
            }
            // Checked under the same lock a new client is counted under, so a
            // connection accepted a moment ago is never talking to a corpse.
            let mut registry = hub.registry.lock().unwrap();
            if registry.shutting_down || registry.has_clients() || registry.all().any(|e| e.has_process()) {
                return;
            }
            // Decided under the lock that counts clients and starts sessions:
            // a connection accepted after this is refused, not served by a
            // daemon on its way out.
            registry.shutting_down = true;
            drop(registry);
            hub.leave();
        });
    }

    /// The stop (DM4), as the master hands it on (`S`, D319): every holder
    /// is told to hang its program up, and the process ends once the
    /// programs are gone, or after a short wait.
    ///
    /// From the moment a holder has `HANGUP` the stop is its own — it ends
    /// the program whether or not this daemon waits (DM16). So `stopping`
    /// covers only the writing of the hang-ups: a daemon that dies before
    /// they are all out leaves it, and the next one hangs up whatever it
    /// finds (DM18); once they are written it goes, before any wait. The
    /// next daemon then starts with none (DM13). Whether it did: a daemon
    /// already on its way out goes its own way.
    pub fn shutdown(self: &Arc<Self>) -> bool {
        let entries = {
            let mut registry = self.registry.lock().unwrap();
            if registry.shutting_down {
                return false;
            }
            registry.shutting_down = true;
            // To everyone, subscribed or not: a client that sees this must
            // not start a new daemon (PR7).
            registry.tell_everyone(Update::ShuttingDown);
            registry.all().cloned().collect::<Vec<Arc<Entry>>>()
        };
        // Before any program is hung up: their ends are the stop's, not
        // the person's, and their records stay (DM12c).
        self.keeping.stopping();
        if let Err(error) = std::fs::write(self.dirs.stopping(), b"") {
            tracing::warn!("stopping not written: {error}");
        }
        // Each `HANGUP` is written whole before `kill` returns: a write to
        // the holder's socket, not a wish queued in this process.
        for entry in &entries {
            if let Some(session) = entry.live() {
                session.kill();
            }
        }
        if let Err(error) = std::fs::remove_file(self.dirs.stopping()) {
            tracing::warn!("stopping not removed: {error}");
        }
        let hub = self.clone();
        std::thread::spawn(move || {
            // A process that ignores SIGHUP must not keep the daemon — and the
            // lock, and the socket — for ever. Past the wait the daemon leaves;
            // it does not claim such a process ended (DM4, X3 in the archive).
            let deadline = Instant::now() + SHUTDOWN_WAIT;
            while Instant::now() < deadline && entries.iter().any(|e| e.live().is_some_and(|s| s.is_alive())) {
                std::thread::sleep(Duration::from_millis(20));
            }
            hub.leave();
        });
        true
    }

    /// Asks the owner of the daemon to end it (see `Daemon::close`).
    fn leave(&self) {
        let _ = self.leaving.send(());
    }

    /// Gives every connection the chance to write what is queued for it —
    /// above all `ShuttingDown`, without which a window takes the end for a
    /// crash and starts a new daemon (PR7). Bounded: a client that stopped
    /// reading must not keep the daemon.
    pub fn drain_outboxes(&self) {
        let deadline = Instant::now() + DRAIN_WAIT;
        while Instant::now() < deadline && self.registry.lock().unwrap().undelivered() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn new_run_id() -> String {
    format!("{:016x}", random_u64())
}

pub(super) fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut file, &mut bytes);
    }
    let fallback =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
            ^ (std::process::id() as u64) << 32;
    match u64::from_le_bytes(bytes) {
        0 => fallback,
        value => value,
    }
}
