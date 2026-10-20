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
//! - `sessions` — what clients ask of a session: start, end, rename, pin,
//!   size, colours (`launcher`);
//! - `events` — what a pty says on its own: output, title, folder, exit, and
//!   the look at the foreground processes (`proc_poll_armed`);
//! - `ports` — the ports the sessions listen on (`ports_armed`, `ports`);
//! - `agents` — agents' hooks and the adapters found (`agents`);
//! - `clients` — connections, subscriptions and the GUI seat;
//! - `settings` — `daemon.json` as the daemon reads and serves it (`config`,
//!   `settings`, `tray`, `machine`);
//! - `net` — the glue between the phone's network and the list of clients
//!   (`net`);
//! - `accounts` — the agents' accounts and the Claude Code sessions that
//!   follow a change of account; `login` — a new account's login (D372)
//!   (`accounts`);
//! - `integrations` — the services this host is connected to, and the
//!   agents' MCP file that follows them (`integrations`, D400);
//! - `kept` — the sessions written down for the next daemon, and brought
//!   back by it (`keeper`);
//! - this file — the struct, the screens' and the history's wake-ups
//!   (`pump`, `compress`), and the daemon's end.
//!
//! One type and not five: every one of these parts takes the `registry` lock
//! and most also take an entry's `meta`, and one type is what keeps one lock
//! order in one place. Lock order is `registry` then an entry's `meta`, never
//! the other way round; and `registry` then `config`, which is written under
//! it so that a subscriber's snapshot and every change after it agree (D259).

mod account_startup;
mod accounts;
mod agents;
pub(crate) mod chat;
mod clients;
mod events;
mod integrations;
mod kept;
mod login;
mod net;
mod ports;
mod queue;
mod sessions;
mod settings;
#[cfg(test)]
mod tests;

use std::{
    sync::{
        Arc, Mutex, RwLock, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};

use molf_platform::Dirs;
use molf_proto::{InstalledAgent, Update};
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

/// How long `Shutdown` waits for ptys to end after SIGHUP before leaving.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// How long leaving waits for connections to write what is queued for them.
const DRAIN_WAIT: Duration = Duration::from_secs(1);

pub struct Hub {
    pub dirs: Dirs,
    /// Names this start of the daemon (PR3).
    pub run: String,
    pub started: Instant,
    /// The waits a test shortens (`timing`).
    pub timing: Timing,
    clock: Clock,
    /// Tells whoever owns the daemon that it is time to go.
    leaving: Sender<()>,
    /// The list and its clients, under one lock (`registry.rs`).
    registry: Mutex<Registry>,
    /// The conversations of sessions closed lately, by id, and when: a
    /// delete right after its session's Stop is no outsider's write (D444).
    closed: Mutex<std::collections::HashMap<String, Instant>>,
    /// The screens' pump and the history's compressor wait on these.
    pump: Signal,
    compress: Signal,
    /// The chat's tail waits on this: somebody began to show a chat, or a
    /// conversation moved to another file (D292).
    chat_wake: Signal,

    // sessions
    /// How sessions are started: what a window's hello tells it (D208).
    launcher: Launcher,

    // events
    /// Whether a look at the foreground processes is already scheduled.
    proc_poll_armed: AtomicBool,
    /// Whether a look at the ports is already coming (`ports`, D330).
    ports_armed: AtomicBool,
    /// Whether the periodic look for listeners, including detached ones,
    /// is coming or running.
    ports_recheck: AtomicBool,
    /// What the last look at the ports saw.
    ports: Mutex<crate::ports::Ports>,

    // agents
    /// What became of each agent adapter, as last looked at (DM15).
    agents: Arc<Mutex<Vec<InstalledAgent>>>,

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

    // accounts
    /// The agents' accounts, their usage and the Claude Code sessions
    /// moving between them (D295, D370).
    accounts: crate::accounts::Accounts,

    // integrations
    /// What this host is connected to, and the tokens (D400, D401).
    integrations: crate::integrations::Integrations,

    // kept
    /// Writes `sessions.json` for the next daemon (D296); `None` until the
    /// daemon starts keeping, and when the file could not be cleared.
    keeper: Mutex<Option<molf_platform::persist::Writer>>,

    // voice
    /// The local recogniser, loaded between recordings (D385): one for
    /// every client, which take turns at it.
    whisper: Arc<molf_voice::whisper::Warm>,

    /// The files clients handed to the sessions' programs (D364), each
    /// session's gone with it.
    pub uploads: crate::uploads::Uploads,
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
    pub agents: Arc<Mutex<Vec<InstalledAgent>>>,
    pub timing: Timing,
}

/// How long a closed session's conversation counts as closed by this
/// daemon: its own last write is no sign of an agent outside molf.
const CLOSED_FOR: Duration = Duration::from_secs(10 * 60);

impl Hub {
    /// `entry`'s session is closing: the conversation its agent was in, if
    /// a hook said one, is remembered as closed here.
    pub(crate) fn note_closed(&self, entry: &Entry) {
        let id = entry.meta.lock().unwrap().agent.conversation().map(|c| c.id.clone());
        if let Some(id) = id {
            let mut closed = self.closed.lock().unwrap();
            closed.retain(|_, at| at.elapsed() < CLOSED_FOR);
            closed.insert(id, Instant::now());
        }
    }

    /// Whether conversation `id` was its session's when this daemon closed
    /// that session, lately.
    pub(crate) fn closed_lately(&self, id: &str) -> bool {
        self.closed.lock().unwrap().get(id).is_some_and(|at| at.elapsed() < CLOSED_FOR)
    }

    pub fn new(parts: Parts) -> Arc<Self> {
        let Parts { dirs, config, launcher, tray, leaving, addresses, settings, agents, timing } = parts;
        let clock = Clock::start();
        Arc::new_cyclic(|hub: &Weak<Hub>| {
            let net = Arc::new(Net::new(hub.clone(), &dirs, addresses));
            Self {
                net,
                accounts: crate::accounts::Accounts::new(&dirs),
                integrations: crate::integrations::Integrations::new(&dirs),
                keeper: Mutex::new(None),
                uploads: crate::uploads::Uploads::new(dirs.uploads_dir()),
                whisper: molf_voice::whisper::Warm::new(),
                run: new_run_id(),
                started: Instant::now(),
                timing,
                machine: molf_client::machine::local(&dirs),
                clock,
                launcher,
                registry: Mutex::new(Registry::new()),
                closed: Mutex::new(std::collections::HashMap::new()),
                config: RwLock::new(config),
                pump: Signal::default(),
                compress: Signal::default(),
                chat_wake: Signal::default(),
                proc_poll_armed: AtomicBool::new(false),
                ports_armed: AtomicBool::new(false),
                ports_recheck: AtomicBool::new(false),
                ports: Mutex::default(),
                leaving,
                tray,
                dirs,
                settings,
                agents,
            }
        })
    }

    /// Runs `job` on the clock's thread after `delay`.
    pub fn after(&self, delay: Duration, job: impl FnOnce() + Send + 'static) {
        self.clock.after(delay, job);
    }

    /// The local recogniser (D385).
    pub fn whisper(&self) -> &Arc<molf_voice::whisper::Warm> {
        &self.whisper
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
        if !entry.history_touched.swap(true, Ordering::AcqRel) {
            self.compress.raise();
        }
    }

    /// Pages of this session's history were read back: compress them again
    /// once it holds still, whatever the engine's token says.
    pub fn read_history(&self, entry: &Entry) {
        entry.history_read.store(true, Ordering::Release);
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

    /// `Shutdown` (DM4): ptys get SIGHUP, and the process ends once they are
    /// gone. The next daemon starts with none (DM13).
    pub fn shutdown(self: &Arc<Self>) {
        let entries = {
            let mut registry = self.registry.lock().unwrap();
            if registry.shutting_down {
                return;
            }
            registry.shutting_down = true;
            // To everyone, subscribed or not: a client that sees this must
            // not start a new daemon (PR7).
            registry.tell_everyone(Update::ShuttingDown);
            registry.all().cloned().collect::<Vec<Arc<Entry>>>()
        };
        for entry in &entries {
            if let Some(session) = entry.live() {
                session.kill();
            }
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
