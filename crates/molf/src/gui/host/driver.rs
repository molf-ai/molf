//! The window's link to the daemon (DM1, PR16, A7).
//!
//! Everything that may wait — finding the daemon, starting one, the socket —
//! happens off the GPUI thread. What comes back travels through one
//! `futures` channel, which is what wakes GPUI: a foreign thread never touches
//! an entity, it only sends (A7). Answers to calls travel through the same
//! channel as the daemon's news, so the window takes them in the order the
//! daemon sent them.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use molf_client::{
    Client, Event,
    daemon::{NoDaemon, server_beside_exe},
    reach::{Askpass, Fault, Local, Ssh, Unreached},
};
use molf_platform::Dirs;
use molf_proto::{
    Call, CallError, CallResult, ClientHello, DESKTOP_VARS, Encoding, Machine, ProtocolError, ProxyStatus, Role,
    ServerHello, Transport, Update,
};
use parking_lot::Mutex;

pub enum DriverEvent {
    /// Connected. The client is what the link's calls go through and what
    /// terminals talk to directly — input and screens; a stand-in daemon in
    /// the tests has none. Handed to the link, which is its one keeper
    /// (`ClientSlot`). The machine is what the daemon's hello said of the
    /// one it runs on.
    Connected(Option<Arc<Client>>, Box<Machine>),
    /// Could not connect or start a daemon.
    Failed(Failure),
    Update(Update),
    /// The answer to a call made with [`Link::request`], in its place among
    /// the updates.
    Reply {
        token: u64,
        result: CallResult,
    },
    Closed {
        intended: bool,
    },
    /// Another host answered, and cannot be served as it is (D202,
    /// D204): what is needed is the person's.
    Refused(Refusal),
    /// This build's `molf-server` on its way over (D212): bytes sent of all.
    Installing {
        sent: u64,
        size: u64,
    },
    /// It is there, or why not.
    Installed(Result<(), Failure>),
    /// This machine's daemon, still starting, waits for the person to
    /// answer the keyring's password window (DM12b) — or no longer does.
    KeyringWait(bool),
}

/// What a link's channel carries: an event, and the try it belongs to.
/// `None` is news of no try — a call's answer, a copy of the server.
pub type Tagged = (Option<Attempt>, DriverEvent);

/// Where one try sends its news: a try's events carry its number, so the
/// link can tell those of a try it has since given up on. A killed `ssh`'s
/// thread still reports its end — and, unnumbered, that end would be taken
/// for the try now running: its question answered no, its link marked
/// lost and tried again on top of it.
#[derive(Clone)]
pub struct Events {
    attempt: Option<Attempt>,
    sender: UnboundedSender<Tagged>,
}

impl Events {
    /// Sends `event` as this try's; false once nobody listens.
    pub fn send(&self, event: DriverEvent) -> bool {
        self.sender.unbounded_send((self.attempt, event)).is_ok()
    }
}

pub use molf_core::link::{Attempt, Failure, Refusal};

/// Another host before its daemon has answered: nothing known but the
/// name it goes by. This machine before its daemon answers is
/// `molf_client::machine::local`, read as the daemon reads it (D231).
pub fn unknown(name: &str) -> Machine {
    Machine { hostname: name.to_string(), name: name.to_string(), ..Machine::default() }
}

/// Where the window's calls go: the daemon behind its socket, or, in layer 2
/// of the tests (TS2), a stand-in that answers in the same way.
pub trait Backend: 'static {
    /// Connect in the background, starting this machine's daemon when none
    /// runs. The outcome and every update after it arrive through `events`.
    fn connect(&self, events: Events);
    /// A call while the link has no client — before the first connection,
    /// or with a stand-in daemon that answers in its place. A real daemon
    /// is spoken to only through the client.
    fn request(&self, call: Call, reply: Box<dyn FnOnce(CallResult) + Send>) {
        let _ = call;
        reply(CallResult::Error(CallError::failed("not connected")));
    }
    /// The next connection replaces a daemon of another build there (D204).
    fn replace_next(&self) {}
    /// The next connection starts no daemon: one was restarted a moment
    /// ago, and whoever restarted it starts the next (`RESTART_HOLD`).
    /// Only this machine's: the window starts no daemon elsewhere but
    /// through its proxy there.
    fn hold_next(&self) {}
    /// A question of this host's `ssh` is open in the window, or no
    /// longer: the wait for the first link does not run while a person
    /// types (D213).
    fn asking(&self, open: bool) {
        let _ = open;
    }
    /// Asks this machine's daemon to stop (DM4): of its master, as every
    /// stop is asked, never over the link (D319). Another host's is not
    /// this window's to stop.
    fn stop(&self) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    /// Puts this build's `molf-server` at `path` over there (D212); the
    /// progress and the outcome arrive through `events`.
    fn install(&self, path: String, events: Events) {
        let _ = path;
        events.send(DriverEvent::Installed(Err(Failure::Unexpected)));
    }
    /// Ends the copy `install` began (D345).
    fn stop_install(&self) {}
}

/// The client of a link's present connection, where everyone who needs
/// it reads it: the link, which sets it as `Connected` comes in and clears
/// it as the link closes, its calls, and the terminal views of its
/// sessions, which are handed this slot when they are made. A view reads
/// it whenever it sends, so the client replaced after a reconnect is the
/// one it reaches. One slot per link: there is no second place a client of
/// a host is kept. On the GPUI thread only.
#[derive(Clone, Default)]
pub struct ClientSlot(Rc<RefCell<Slot>>);

#[derive(Default)]
struct Slot {
    client: Option<Arc<Client>>,
    /// What was typed while a daemon that said it restarts was away, for
    /// the next one — the same rule as the phone's.
    held: molf_core::link::held::Held,
}

impl ClientSlot {
    /// `None` while the link is not connected: callers do nothing then,
    /// and the interface shows that they cannot (W28).
    pub fn get(&self) -> Option<Arc<Client>> {
        self.0.borrow().client.clone().filter(|client| client.is_connected())
    }

    /// The daemon said it restarts: what is typed from now on is kept until
    /// the next connection, for `molf_core::link::held::HOLD_INPUT`.
    pub fn hold_input(&self) {
        self.0.borrow_mut().held.start(std::time::Instant::now());
    }

    /// Whether typing is held now: a view takes keys although it is not
    /// connected.
    pub fn holding(&self) -> bool {
        self.0.borrow().held.holding(std::time::Instant::now())
    }

    /// Input for a session: sent, held for the next daemon, or — neither
    /// connected nor holding — dropped, as the view shows it would be.
    pub fn input(&self, session: molf_proto::SessionId, incarnation: u32, event: molf_proto::InputEvent) {
        if let Some(client) = self.get() {
            client.input(session, incarnation, event);
            return;
        }
        self.0.borrow_mut().held.keep(std::time::Instant::now(), session, incarnation, event);
    }

    fn set(&self, client: Option<Arc<Client>>) -> Option<Arc<Client>> {
        let mut slot = self.0.borrow_mut();
        // The next connection takes what was held, in the order typed.
        if let Some(client) = &client {
            for (session, incarnation, event) in slot.held.release(std::time::Instant::now()) {
                client.input(session, incarnation, event);
            }
        }
        std::mem::replace(&mut slot.client, client)
    }
}

pub struct Driver {
    /// Before the backend: dropped, the link says goodbye on its
    /// connection before whatever carries it — another host's `ssh` —
    /// is ended.
    client: ClientSlot,
    backend: Box<dyn Backend>,
    sender: UnboundedSender<Tagged>,
}

impl Driver {
    pub fn new(backend: Box<dyn Backend>) -> (Self, UnboundedReceiver<Tagged>) {
        let (sender, receiver) = unbounded();
        (Self { client: ClientSlot::default(), backend, sender }, receiver)
    }

    /// News of no try in particular.
    fn untied(&self) -> Events {
        Events { attempt: None, sender: self.sender.clone() }
    }

    /// The client of the present connection, for the views that talk to
    /// the daemon themselves.
    pub fn client(&self) -> &ClientSlot {
        &self.client
    }

    /// The connection came up with `client`, or went down (`None`).
    pub fn set_client(&self, client: Option<Arc<Client>>) {
        self.client.set(client);
    }

    /// Try `attempt`, in the background, starting a daemon that is not
    /// running: only when the link's core says so (PR16).
    pub fn connect(&self, attempt: Attempt) {
        self.backend.connect(Events { attempt: Some(attempt), sender: self.sender.clone() });
    }

    /// The next connection replaces a daemon of another build (D204).
    pub fn replace_next(&self) {
        self.backend.replace_next();
    }

    /// The next connection starts no daemon (`RESTART_HOLD`).
    pub fn hold_next(&self) {
        self.backend.hold_next();
    }

    /// Whether a question of this link's `ssh` is open in the window.
    pub fn asking(&self, open: bool) {
        self.backend.asking(open);
    }

    /// This machine's daemon asked to stop (`Backend::stop`).
    pub fn stop(&self) -> std::io::Result<()> {
        self.backend.stop()
    }

    /// This build's server over there, at `path` (D212).
    pub fn install(&self, path: String) {
        self.backend.install(path, self.untied());
    }

    /// The copy under way ends.
    pub fn stop_install(&self) {
        self.backend.stop_install();
    }

    /// A call whose answer arrives through the same channel as the updates.
    /// An answer that travelled its own way could be overtaken by an update
    /// sent after it — a screen after an `Attach`, a removal after a `Spawn` —
    /// and then be taken in against a newer picture.
    pub fn request(&self, call: Call, token: u64) {
        let events = self.untied();
        let reply = move |result| {
            events.send(DriverEvent::Reply { token, result });
        };
        match self.client.0.borrow().client.as_ref() {
            Some(client) => client.request_with(call, reply),
            None => self.backend.request(call, Box::new(reply)),
        }
    }
}

impl Drop for Driver {
    /// The window let go of the link: a goodbye on the connection, so the
    /// daemon does not log a reset (`Client::close`).
    fn drop(&mut self) {
        if let Some(client) = self.client.set(None) {
            client.close(Duration::from_millis(200));
        }
    }
}

/// The daemon behind its socket (DM1).
pub struct Daemon {
    dirs: Dirs,
    encoding: Encoding,
    /// The next connection replaces a daemon of another build first (D204).
    replace: Arc<AtomicBool>,
    /// The first connection of this process brings this build: it replaces
    /// a daemon of another build, its sessions kept (DM20). Only the
    /// first: two windows of two builds would replace each other in turn
    /// on every reconnect.
    brought: Arc<AtomicBool>,
    /// The next connection starts no daemon (`RESTART_HOLD`).
    hold: Arc<AtomicBool>,
}

impl Daemon {
    pub fn new(dirs: Dirs, encoding: Encoding) -> Self {
        Self { dirs, encoding, replace: Arc::default(), brought: Arc::default(), hold: Arc::default() }
    }
}

impl Backend for Daemon {
    fn replace_next(&self) {
        self.replace.store(true, Ordering::Release);
    }

    fn stop(&self) -> std::io::Result<()> {
        molf_platform::running::ask_stop(&self.dirs).map(drop)
    }

    fn hold_next(&self) {
        self.hold.store(true, Ordering::Release);
    }

    fn connect(&self, sender: Events) {
        let (dirs, encoding) = (self.dirs.clone(), self.encoding);
        let replace = self.replace.swap(false, Ordering::AcqRel);
        let start = !self.hold.swap(false, Ordering::AcqRel);
        let bring = !self.brought.swap(true, Ordering::AcqRel);
        std::thread::Builder::new()
            .name("daemon-connect".into())
            .spawn(move || {
                // A daemon of another protocol would not understand a word
                // of ours (D99): named from its files, never spoken to
                // (D204). One of another build that speaks ours is ours
                // (D286). On the person's word it is replaced by this one.
                let this = env!("MOLF_BUILD");
                // Nothing in the window gives up on a daemon that is
                // starting: a machine under load takes what it takes (DM1,
                // D66), and the window says it is connecting.
                let local = Local::new(dirs.clone(), molf_proto::WIRE);
                let server = || server_beside_exe().map_err(std::io::Error::from);
                let stream = match local.reach(server, start, bring.then_some(this), replace) {
                    Ok(stream) => stream,
                    Err(NoDaemon::OtherBuild { build }) => {
                        let refusal = Refusal::OtherBuild { daemon: build, this: this.to_string() };
                        sender.send(DriverEvent::Refused(refusal));
                        return;
                    }
                    Err(NoDaemon::NotStopped(error)) => {
                        sender.send(DriverEvent::Failed(Failure::OldStayed(error.to_string())));
                        return;
                    }
                    // A daemon that cannot start says why in its log. The
                    // window sets no `cancel`: `Cancelled` is a daemon that
                    // never served, like `GaveUp`.
                    Err(error @ (NoDaemon::NotStarted(_) | NoDaemon::Cancelled | NoDaemon::GaveUp(_))) => {
                        let detail = match error {
                            NoDaemon::NotStarted(error) => Some(error.to_string()),
                            _ => None,
                        };
                        let log = dirs.daemon_log().display().to_string();
                        sender.send(DriverEvent::Failed(Failure::HereNotStarted { detail, log }));
                        return;
                    }
                    Err(NoDaemon::NotRunning(error)) => {
                        sender.send(DriverEvent::Failed(Failure::Here(error.to_string())));
                        return;
                    }
                };
                let name = format!("molf-gui/{}", env!("CARGO_PKG_VERSION"));
                // Where this window's desktop is: the daemon starts its
                // sessions there (D208).
                let hello = ClientHello::new(&name, Role::Window { desktop: Some(desktop()) });
                // The daemon answers once its sessions are back; while its
                // start waits for the person at the keyring's password
                // window, the window says so instead of "Connecting…".
                let answered = Arc::new(AtomicBool::new(false));
                watch_keyring_wait(dirs.keyring_wait(), answered.clone(), sender.clone());
                let connection = molf_client::over(stream, encoding, hello);
                answered.store(true, Ordering::Release);
                start_client(connection, &sender, Failure::Here);
            })
            .expect("connect thread");
    }
}

/// Looks at the daemon's mark of its wait for the keyring
/// (`Dirs::keyring_wait`) until `answered`, and says each change. A look
/// five times a second at one file, and only while connecting: the wait is
/// a person's, not a machine's.
fn watch_keyring_wait(mark: std::path::PathBuf, answered: Arc<AtomicBool>, sender: Events) {
    let spawned = std::thread::Builder::new().name("keyring-wait".into()).spawn(move || {
        let mut said = false;
        while !answered.load(Ordering::Acquire) {
            let waiting = mark.exists();
            if waiting != said {
                said = waiting;
                sender.send(DriverEvent::KeyringWait(waiting));
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        if said {
            sender.send(DriverEvent::KeyringWait(false));
        }
    });
    if let Err(error) = spawned {
        tracing::debug!("the daemon's wait for the keyring is not watched: {error}");
    }
}

/// The client over a connection just made, and `Connected` — or `Failed`
/// — to the shell. The connection's thread starts inside `Client::start`
/// and may hear the stream close before `Connected` is sent from here. A
/// `Closed` ahead of its `Connected` would leave the window holding a dead
/// client as if it were the live one: the thread's news waits at this gate
/// until `Connected` is out.
fn start_client<S: Transport>(
    connection: Result<(molf_proto::Framed<S>, ServerHello), ProtocolError>,
    sender: &Events,
    failure: fn(String) -> Failure,
) {
    let events = sender.clone();
    let gate = Arc::new(Mutex::new(()));
    let held = gate.lock();
    let reader_gate = gate.clone();
    let started = connection.and_then(|(framed, hello)| {
        let machine = hello.machine.clone();
        Client::start(
            framed,
            hello,
            Box::new(move |event| {
                let _order = reader_gate.lock();
                events.send(match event {
                    Event::Update(update) => DriverEvent::Update(*update),
                    Event::Closed { intended } => DriverEvent::Closed { intended },
                });
            }),
        )
        .map(|client| (client, machine))
    });
    sender.send(match started {
        Ok((client, machine)) => DriverEvent::Connected(Some(client), Box::new(machine)),
        Err(error) => DriverEvent::Failed(failure(error.to_string())),
    });
    drop(held);
}

/// Another host's daemon (D201), through `molf_client::reach::Ssh`.
///
/// This is the window's handle: when it goes, the host is out of the
/// window, and its `ssh` ends here and now — whatever thread is still
/// waiting on it. The threads hold only the `Ssh`, which ends nothing.
pub struct Remote {
    ssh: Arc<Ssh>,
    encoding: Encoding,
    /// The next attempt replaces a daemon of another build (D204).
    replace: Arc<AtomicBool>,
    /// As `Daemon::brought`, for the host over there.
    brought: Arc<AtomicBool>,
}

impl Remote {
    pub fn new(name: String, dirs: &Dirs, encoding: Encoding) -> Self {
        // `ssh` asks its questions through this very executable, which
        // takes them to this window's socket (D213).
        let askpass = std::env::current_exe().ok().map(|me| Askpass {
            program: me,
            env: vec![
                (crate::askpass::VARIABLE.into(), crate::askpass::socket(&dirs.runtime).into()),
                (crate::askpass::HOST.into(), name.clone().into()),
            ],
        });
        Self {
            ssh: Arc::new(Ssh::new(name, &dirs.runtime, askpass)),
            encoding,
            replace: Arc::default(),
            brought: Arc::default(),
        }
    }
}

/// Why a try at another host ended, as the link takes it. The build a
/// missing server should be is this one: the window asked for it.
fn unreached(unreached: Unreached) -> DriverEvent {
    match unreached {
        Unreached::Fault(fault) => DriverEvent::Failed(failure(fault)),
        Unreached::Answered(ProxyStatus::BuildMismatch { daemon, proxy }) => {
            DriverEvent::Refused(Refusal::OtherBuild { daemon, this: proxy })
        }
        Unreached::Answered(ProxyStatus::Missing { platform, path }) => {
            DriverEvent::Refused(Refusal::ServerMissing { build: env!("MOLF_BUILD").to_string(), platform, path })
        }
        Unreached::Answered(ProxyStatus::Failed { log }) => {
            DriverEvent::Failed(Failure::ServerFailed(log.filter(|log| !log.is_empty())))
        }
        Unreached::Answered(ProxyStatus::Ready | ProxyStatus::Unknown) => DriverEvent::Failed(Failure::Unexpected),
    }
}

fn failure(fault: Fault) -> Failure {
    match fault {
        Fault::Said(said) => Failure::Said(said),
        Fault::NoSsh(detail) => Failure::NoSsh(detail),
        Fault::NoAnswer => Failure::NoAnswer,
        Fault::Closed => Failure::Closed,
        Fault::Socket(detail) => Failure::Daemon(detail),
        Fault::Copy(detail) => Failure::Copy(detail),
    }
}

impl Backend for Remote {
    fn connect(&self, sender: Events) {
        let (ssh, encoding) = (self.ssh.clone(), self.encoding);
        let replace = self.replace.swap(false, Ordering::AcqRel);
        let bring = !self.brought.swap(true, Ordering::AcqRel);
        std::thread::Builder::new()
            .name("remote-connect".into())
            .spawn(move || match ssh.connect(env!("MOLF_BUILD"), bring, replace) {
                Ok(stream) => {
                    let name = format!("molf-gui/{}", env!("CARGO_PKG_VERSION"));
                    let connection = molf_client::over(stream, encoding, ClientHello::new(&name, Role::WindowAfar));
                    start_client(connection, &sender, Failure::Daemon);
                }
                Err(why) => {
                    sender.send(unreached(why));
                }
            })
            .expect("connect thread");
    }

    fn replace_next(&self) {
        self.replace.store(true, Ordering::Release);
    }

    fn asking(&self, open: bool) {
        self.ssh.asking(open);
    }

    /// This executable's `molf-server` to `path` over there (D212), and
    /// the holder its sessions run under beside it (DM13–DM20). The
    /// holder first: a server in its place is what says the copy is done.
    fn stop_install(&self) {
        self.ssh.stop_copy();
    }

    fn install(&self, path: String, events: Events) {
        self.ssh.copy_begins();
        let ssh = self.ssh.clone();
        std::thread::Builder::new()
            .name("remote-install".into())
            .spawn(move || {
                let progress = events.clone();
                let holder_there = match path.rsplit_once('/') {
                    Some((dir, _)) => format!("{dir}/molf-hold"),
                    None => "molf-hold".to_string(),
                };
                let outcome = match server_beside_exe() {
                    Ok(local) => ssh
                        .put_file(&local.with_file_name("molf-hold"), &holder_there, |_, _| {})
                        .and_then(|()| {
                            ssh.put_file(&local, &path, move |sent, size| {
                                progress.send(DriverEvent::Installing { sent, size });
                            })
                        })
                        .map_err(failure),
                    Err(error) => Err(Failure::Copy(error.to_string())),
                };
                events.send(DriverEvent::Installed(outcome));
            })
            .expect("install thread");
    }
}

impl Drop for Remote {
    /// The window let go of the host: its link and its copy end here
    /// and now. The connection itself said goodbye already (`Link`'s drop).
    fn drop(&mut self) {
        self.ssh.let_go();
    }
}

/// The variables of [`DESKTOP_VARS`] this process has: where it draws.
fn desktop() -> Vec<(String, String)> {
    DESKTOP_VARS.iter().filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::host::status::Describe as _;

    /// molf there could not start its daemon: the window says so with
    /// where its log is there — not "no answer" (RM5).
    #[test]
    fn a_daemon_that_could_not_start_there_names_its_log() {
        let log = "/home/u/.local/state/molf/daemon.log";
        let DriverEvent::Failed(failure) =
            unreached(Unreached::Answered(ProxyStatus::Failed { log: Some(log.into()) }))
        else {
            panic!("not a failure")
        };
        assert_eq!(failure, Failure::ServerFailed(Some(log.into())));
        assert!(failure.describe().contains(log));
        let empty = unreached(Unreached::Answered(ProxyStatus::Failed { log: Some(String::new()) }));
        assert!(matches!(empty, DriverEvent::Failed(Failure::ServerFailed(None))));
    }

    /// The server missing there is missing of this build, the one the
    /// window asked for.
    #[test]
    fn a_missing_server_is_of_this_build() {
        let missing = ProxyStatus::Missing { platform: "Linux x86_64".into(), path: "/h/molf-server".into() };
        let DriverEvent::Refused(Refusal::ServerMissing { build, .. }) = unreached(Unreached::Answered(missing)) else {
            panic!("not refused")
        };
        assert_eq!(build, env!("MOLF_BUILD"));
    }
}
