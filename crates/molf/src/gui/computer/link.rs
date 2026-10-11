//! The window's line to the daemon (DM1, PR16, A7).
//!
//! Everything that may wait — finding the daemon, starting one, the socket —
//! happens off the GPUI thread. What comes back travels through one
//! `futures` channel, which is what wakes GPUI: a foreign thread never touches
//! an entity, it only sends (A7). Answers to calls travel through the same
//! channel as the daemon's news, so the window takes them in the order the
//! daemon sent them.

use std::{
    cell::{Cell, RefCell},
    os::unix::net::UnixStream,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use molf_client::{Client, Event, daemon::NoDaemon};
use molf_platform::Dirs;
use molf_proto::{
    Call, CallError, CallResult, ClientHello, DESKTOP_VARS, Encoding, Machine, ProtocolError, Role, ServerHello,
    Transport, Update,
};

use crate::t;

pub enum LinkEvent {
    /// Connected. The client is what the line's calls go through and what
    /// terminals talk to directly — input and screens; a stand-in daemon in
    /// the tests has none. Handed to the line, which is its one keeper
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
    /// Another computer answered, and cannot be served as it is (D202,
    /// D204): what is needed is the person's.
    Refused(Refusal),
    /// This build's `molf-server` on its way over (D212): bytes sent of all.
    Installing {
        sent: u64,
        size: u64,
    },
    /// It is there, or why not.
    Installed(Result<(), Failure>),
}

/// What a line's channel carries: an event, and the try it belongs to.
/// `None` is news of no try — a call's answer, a copy of the server.
pub type Tagged = (Option<u64>, LinkEvent);

/// Where one try sends its news: a try's events carry its number, so the
/// line can tell those of a try it has since given up on. A killed `ssh`'s
/// thread still reports its end — and, unnumbered, that end would be taken
/// for the try now running: its question answered no, its line marked
/// lost and tried again on top of it.
#[derive(Clone)]
pub struct Events {
    attempt: Option<u64>,
    sender: UnboundedSender<Tagged>,
}

impl Events {
    /// Sends `event` as this try's; false once nobody listens.
    pub fn send(&self, event: LinkEvent) -> bool {
        self.sender.unbounded_send((self.attempt, event)).is_ok()
    }
}

/// Why a line could not be made. `Said` is `ssh`'s own last line — data,
/// shown as it came, the way a terminal would have shown it; everything
/// else is molf's own reason, worded by the window through the catalogue,
/// with the system's words only as a detail (D222).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// What `ssh` said last on its way out.
    Said(String),
    /// `ssh` itself could not be run.
    NoSsh(String),
    /// Nothing came back within the wait, and `ssh` said nothing.
    NoAnswer,
    /// The line closed before molf there said a word, and `ssh` said
    /// nothing.
    Closed,
    /// molf there could not start its daemon (`{"status":"failed"}`), with
    /// where its log is there, when the proxy named it.
    ServerFailed(Option<String>),
    /// molf there answered with something this build does not know.
    Unexpected,
    /// This machine's daemon of another build did not stop for this one.
    OldStayed(String),
    /// The line to the daemon there broke during the handshake.
    Daemon(String),
    /// This machine's daemon could not be reached or started, or its line
    /// broke during the handshake: not "there", and its log is here.
    Here(String),
    /// This machine's file could not be read or the copy not written.
    Copy(String),
}

impl Failure {
    /// `ssh`'s own words, when that is what this is.
    pub fn said(&self) -> Option<&str> {
        match self {
            Failure::Said(said) => Some(said),
            _ => None,
        }
    }

    /// molf's reason as a sentence; `ssh`'s words as they came.
    pub fn describe(&self) -> String {
        match self {
            Failure::Said(said) => said.clone(),
            Failure::NoSsh(detail) => t!("link-failed-no-ssh", detail = detail.as_str()),
            Failure::NoAnswer => t!("link-failed-no-answer"),
            Failure::Closed => t!("link-failed-closed"),
            Failure::ServerFailed(None) => t!("link-failed-server"),
            Failure::ServerFailed(Some(log)) => t!("link-failed-server-log", log = log.as_str()),
            Failure::Unexpected => t!("link-failed-unexpected"),
            Failure::OldStayed(detail) => t!("link-failed-old-stayed", detail = detail.as_str()),
            Failure::Daemon(detail) => t!("link-failed-daemon", detail = detail.as_str()),
            Failure::Here(detail) => t!("link-failed-here", detail = detail.as_str()),
            Failure::Copy(detail) => t!("link-failed-copy", detail = detail.as_str()),
        }
    }
}

impl std::fmt::Display for Failure {
    /// For the log: the variant and its detail, in English for a developer.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Why another computer's line was refused before the protocol: codes, as
/// the proxy's status line gives them; the window words them (D204).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// No `molf-server` of this build at `path` there (D202). `platform`
    /// is what `uname -sm` says, so the right build can be fetched.
    ServerMissing { build: String, platform: String, path: String },
    /// A daemon of another build runs there (D204), with this many
    /// sessions, counted by its processes here or by the proxy there;
    /// `None` where they could not be read (D223).
    OtherBuild { daemon: String, this: String, sessions: Option<usize> },
}

/// Another computer before its daemon has answered: nothing known but the
/// name it goes by. This machine before its daemon answers is
/// `molf_client::machine::local`, read as the daemon reads it (D231).
pub fn unknown(name: &str) -> Machine {
    Machine { host: name.to_string(), name: name.to_string(), ..Machine::default() }
}

/// Where the window's calls go: the daemon behind its socket, or, in layer 2
/// of the tests (TS2), a stand-in that answers in the same way.
pub trait Backend: 'static {
    /// Connect in the background, starting this machine's daemon when none
    /// runs. The outcome and every update after it arrive through `events`.
    fn connect(&self, events: Events);
    /// A call while the line has no client — before the first connection,
    /// or with a stand-in daemon that answers in its place. A real daemon
    /// is spoken to only through the client.
    fn request(&self, call: Call, reply: Box<dyn FnOnce(CallResult) + Send>) {
        let _ = call;
        reply(CallResult::Error(CallError::failed("not connected")));
    }
    /// The next connection replaces a daemon of another build there (D204).
    fn replace_next(&self) {}
    /// A question of this computer's `ssh` is open in the window, or no
    /// longer: the wait for the first line does not run while a person
    /// types (D213).
    fn asking(&self, open: bool) {
        let _ = open;
    }
    /// Puts this build's `molf-server` at `path` over there (D212); the
    /// progress and the outcome arrive through `events`.
    fn install(&self, path: String, events: Events) {
        let _ = path;
        events.send(LinkEvent::Installed(Err(Failure::Unexpected)));
    }
}

/// The client of a line's present connection, where everyone who needs
/// it reads it: the line, which sets it as `Connected` comes in and clears
/// it as the line closes, its calls, and the terminal views of its
/// sessions, which are handed this slot when they are made. A view reads
/// it whenever it sends, so the client replaced after a reconnect is the
/// one it reaches. One slot per line: there is no second place a client of
/// a computer is kept. On the GPUI thread only.
#[derive(Clone, Default)]
pub struct ClientSlot(Rc<RefCell<Option<Arc<Client>>>>);

impl ClientSlot {
    /// `None` while the line is not connected: callers do nothing then,
    /// and the interface shows that they cannot (W28).
    pub fn get(&self) -> Option<Arc<Client>> {
        self.0.borrow().clone().filter(|client| client.is_connected())
    }

    fn set(&self, client: Option<Arc<Client>>) -> Option<Arc<Client>> {
        self.0.replace(client)
    }
}

pub struct Link {
    /// Before the backend: dropped, the line says goodbye on its
    /// connection before whatever carries it — another computer's `ssh` —
    /// is ended.
    client: ClientSlot,
    backend: Box<dyn Backend>,
    sender: UnboundedSender<Tagged>,
    /// The number of the latest try; news of an earlier one is stale.
    attempt: Cell<u64>,
}

impl Link {
    pub fn new(backend: Box<dyn Backend>) -> (Self, UnboundedReceiver<Tagged>) {
        let (sender, receiver) = unbounded();
        (Self { client: ClientSlot::default(), backend, sender, attempt: Cell::new(0) }, receiver)
    }

    /// Whether news of try `attempt` is still wanted: it is of no try, or
    /// of the latest one.
    pub fn current(&self, attempt: Option<u64>) -> bool {
        attempt.is_none_or(|attempt| attempt == self.attempt.get())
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

    /// Connects in the background, starting a daemon that is not running.
    /// After an explicit Shutdown nobody calls this by itself: the line is
    /// not tried again (`Reconnect`), and only the person's Start does — a
    /// window merely left open must not undo the stop (PR16).
    pub fn connect(&self) {
        self.attempt.set(self.attempt.get() + 1);
        self.backend.connect(Events { attempt: Some(self.attempt.get()), sender: self.sender.clone() });
    }

    /// The next connection replaces a daemon of another build (D204).
    pub fn replace_next(&self) {
        self.backend.replace_next();
    }

    /// Whether a question of this line's `ssh` is open in the window.
    pub fn asking(&self, open: bool) {
        self.backend.asking(open);
    }

    /// This build's server over there, at `path` (D212).
    pub fn install(&self, path: String) {
        self.backend.install(path, self.untied());
    }

    /// A call whose answer arrives through the same channel as the updates.
    /// An answer that travelled its own way could be overtaken by an update
    /// sent after it — a screen after an `Attach`, a removal after a `Spawn` —
    /// and then be taken in against a newer picture.
    pub fn request(&self, call: Call, token: u64) {
        let events = self.untied();
        let reply = move |result| {
            events.send(LinkEvent::Reply { token, result });
        };
        match self.client.0.borrow().as_ref() {
            Some(client) => client.request_with(call, reply),
            None => self.backend.request(call, Box::new(reply)),
        }
    }
}

impl Drop for Link {
    /// The window let go of the line: a goodbye on the connection, so the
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
    /// The next connection stops a daemon of another build first (D204).
    replace: Arc<AtomicBool>,
}

impl Daemon {
    pub fn new(dirs: Dirs, encoding: Encoding) -> Self {
        Self { dirs, encoding, replace: Arc::default() }
    }
}

impl Backend for Daemon {
    fn replace_next(&self) {
        self.replace.store(true, std::sync::atomic::Ordering::Release);
    }

    fn connect(&self, sender: Events) {
        let (dirs, encoding) = (self.dirs.clone(), self.encoding);
        let replace = self.replace.swap(false, std::sync::atomic::Ordering::AcqRel);
        std::thread::Builder::new()
            .name("daemon-connect".into())
            .spawn(move || {
                // A daemon of another build would not understand a word of
                // ours (D99): named from its files, never spoken to (D204).
                // On the person's word it is stopped for this one.
                let this = env!("MOLF_BUILD");
                // Nothing in the window gives up on a daemon that is
                // starting: a machine under load takes what it takes (DM1,
                // D66), and the window says it is connecting.
                let wait = molf_client::daemon::Wait::default();
                let mut spawn = || molf_client::daemon::spawn(&server_binary()?, &dirs);
                let stream = match molf_client::daemon::ensure(&dirs, this, Some(&mut spawn), replace, &wait) {
                    Ok(stream) => stream,
                    Err(NoDaemon::OtherBuild { build, sessions }) => {
                        let refusal = Refusal::OtherBuild { daemon: build, this: this.to_string(), sessions };
                        sender.send(LinkEvent::Refused(refusal));
                        return;
                    }
                    Err(NoDaemon::NotStopped(error)) => {
                        sender.send(LinkEvent::Failed(Failure::OldStayed(error.to_string())));
                        return;
                    }
                    // A daemon that cannot start says why in its log.
                    Err(error @ (NoDaemon::NotStarted(_) | NoDaemon::Cancelled | NoDaemon::GaveUp(_))) => {
                        let detail = format!("{error}; see {}", dirs.daemon_log().display());
                        sender.send(LinkEvent::Failed(Failure::Here(detail)));
                        return;
                    }
                    Err(error @ NoDaemon::NotRunning(_)) => {
                        sender.send(LinkEvent::Failed(Failure::Here(error.to_string())));
                        return;
                    }
                };
                let name = format!("molf-gui/{}", env!("CARGO_PKG_VERSION"));
                // Where this window's desktop is: the daemon starts its
                // sessions there (D208).
                let hello = ClientHello::new(&name, Role::Window { desktop: Some(desktop()) });
                let connection = molf_client::over(stream, encoding, hello);
                start_client(connection, &sender, Failure::Here);
            })
            .expect("connect thread");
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
    let held = gate.lock().unwrap();
    let reader_gate = gate.clone();
    let started = connection.and_then(|(framed, hello)| {
        let machine = hello.machine.clone();
        Client::start(
            framed,
            hello,
            Box::new(move |event| {
                let _order = reader_gate.lock().unwrap();
                events.send(match event {
                    Event::Update(update) => LinkEvent::Update(*update),
                    Event::Closed { intended } => LinkEvent::Closed { intended },
                });
            }),
        )
        .map(|client| (client, machine))
    });
    sender.send(match started {
        Ok((client, machine)) => LinkEvent::Connected(Some(client), Box::new(machine)),
        Err(error) => LinkEvent::Failed(failure(error.to_string())),
    });
    drop(held);
}

/// Another computer's daemon (D201): the system's `ssh` to it, with its
/// configuration, keys, `ProxyJump` and `known_hosts` as in a terminal, and
/// `molf-server proxy` there joining the stream to the daemon's socket. The
/// stream is one end of a socket pair whose other end is `ssh`'s stdin and
/// stdout, so the connection is a unix socket like this machine's.
///
/// This is the window's handle: when it goes, the computer is out of the
/// window, and its `ssh` ends here and now — whatever thread is still
/// waiting on it. The threads hold only [`Reach`], which ends nothing.
pub struct Remote {
    reach: Arc<Reach>,
}

/// What the window's handle and its threads share.
struct Reach {
    /// What `ssh` knows the computer by.
    name: String,
    encoding: Encoding,
    /// Where `ssh` keeps the master connection all lines to one host share.
    control: PathBuf,
    children: Mutex<Children>,
    /// The next attempt replaces a daemon of another build (D204).
    replace: AtomicBool,
    /// Where this window takes `ssh`'s questions (D213).
    askpass: PathBuf,
    /// A question of this computer's is open in the window: the waits
    /// below are paused.
    asking: AtomicBool,
    /// `ssh` itself; another program in the tests.
    program: PathBuf,
    /// How long a copy may go without a byte moving (`put_file`).
    stall: Duration,
}

/// The `ssh` processes of a computer: one trying or holding the line, one
/// copying the server. Each is killed and waited for when it is done with
/// or replaced, so none is left a zombie.
#[derive(Default)]
struct Children {
    connect: Option<std::process::Child>,
    install: Option<std::process::Child>,
    /// The window let go of the computer: a process started after that is
    /// ended at once.
    gone: bool,
}

#[derive(Clone, Copy)]
enum Slot {
    Connect,
    Install,
}

impl Children {
    fn slot(&mut self, slot: Slot) -> &mut Option<std::process::Child> {
        match slot {
            Slot::Connect => &mut self.connect,
            Slot::Install => &mut self.install,
        }
    }
}

fn end(mut child: std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// How long the first line may take: an `ssh` handshake, a jump host, a
/// `molf-server` that starts its daemon in a login shell.
const STATUS_WAIT: Duration = Duration::from_secs(60);
/// How often the waits look whether a question is open, or a process ended.
const STATUS_SLICE: Duration = Duration::from_millis(250);
/// How long a copy of the server may go without a byte moving before it is
/// given up: the line is dead, and Installing must not show for ever.
const INSTALL_STALL: Duration = Duration::from_secs(60);

impl Remote {
    pub fn new(name: String, dirs: &Dirs, encoding: Encoding) -> Self {
        Self::with_program(name, dirs, encoding, PathBuf::from("ssh"), INSTALL_STALL)
    }

    fn with_program(name: String, dirs: &Dirs, encoding: Encoding, program: PathBuf, stall: Duration) -> Self {
        Self {
            reach: Arc::new(Reach {
                name,
                encoding,
                control: dirs.runtime.join("ssh-%C"),
                children: Mutex::default(),
                replace: AtomicBool::new(false),
                askpass: crate::askpass::socket(&dirs.runtime),
                asking: AtomicBool::new(false),
                program,
                stall,
            }),
        }
    }
}

impl Reach {
    /// `ssh` to this computer with the window's options: one master
    /// connection per host, questions asked in the window (D201, D213).
    fn ssh(&self) -> std::process::Command {
        let mut ssh = std::process::Command::new(&self.program);
        ssh.arg("-T")
            .args(["-o", "ControlMaster=auto"])
            .arg("-o")
            .arg(format!("ControlPath={}", self.control.display()))
            .args(["-o", "ControlPersist=60"])
            // A line that died is found out within a minute, not at the
            // next keystroke.
            .args(["-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"]);
        if let Ok(me) = std::env::current_exe() {
            ssh.env("SSH_ASKPASS", me)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env(crate::askpass::VARIABLE, &self.askpass)
                .env(crate::askpass::COMPUTER, &self.name);
        }
        ssh
    }

    /// `child` becomes the one in `slot`, ending the one before; a computer
    /// already out of the window ends it at once instead. Its pid, while
    /// kept.
    fn keep(&self, slot: Slot, child: std::process::Child) -> Option<u32> {
        let mut children = self.children.lock().unwrap();
        if children.gone {
            drop(children);
            end(child);
            return None;
        }
        let id = child.id();
        if let Some(old) = children.slot(slot).replace(child) {
            end(old);
        }
        Some(id)
    }

    /// The process in `slot` is done with, if it is still `id`.
    fn release(&self, slot: Slot, id: u32) {
        let mut children = self.children.lock().unwrap();
        let taken = match children.slot(slot) {
            kept @ Some(_) if kept.as_ref().is_some_and(|c| c.id() == id) => kept.take(),
            _ => None,
        };
        drop(children);
        if let Some(child) = taken {
            end(child);
        }
    }

    /// Whether `id` in `slot` has exited, reaping it if so; `None` when it
    /// is no longer there — replaced, or ended by the window letting go.
    fn exited(&self, slot: Slot, id: u32) -> Option<Option<std::process::ExitStatus>> {
        let mut children = self.children.lock().unwrap();
        let kept = children.slot(slot);
        let child = kept.as_mut().filter(|c| c.id() == id)?;
        match child.try_wait() {
            Ok(Some(status)) => {
                kept.take();
                Some(Some(status))
            }
            Ok(None) => Some(None),
            // Not ours to wait for any more: as good as gone, and not a
            // success.
            Err(_) => {
                use std::os::unix::process::ExitStatusExt as _;
                kept.take();
                Some(Some(std::process::ExitStatus::from_raw(1 << 8)))
            }
        }
    }

    /// The `ssh` holding a line that came up is reaped when it ends — the
    /// line closed, the network went — rather than staying a zombie until
    /// the next attempt.
    fn reap_when_done(self: &Arc<Self>, id: u32) {
        let this = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("ssh-reaper".into()).spawn(move || {
            loop {
                std::thread::sleep(STATUS_SLICE * 4);
                let Some(reach) = this.upgrade() else { return };
                if !matches!(reach.exited(Slot::Connect, id), Some(None)) {
                    return;
                }
            }
        });
    }

    /// Copies this executable's `molf-server` to `path` over there (D212).
    fn put_server(&self, path: &str, events: &Events) -> Result<(), Failure> {
        let local = server_binary().map_err(|e| Failure::Copy(e.to_string()))?;
        self.put_file(&local, path, events)
    }

    /// Copies `local` to `path` over there: into a file beside it, made
    /// executable, then moved in place, so a copy cut short never passes for
    /// the server. A copy that stalls for `stall` (not counting a question
    /// being answered) is given up, and one whose computer is taken out of
    /// the window ends with it.
    fn put_file(&self, local: &std::path::Path, path: &str, events: &Events) -> Result<(), Failure> {
        use std::{
            io::{Read as _, Write as _},
            sync::atomic::{AtomicU64, Ordering},
        };
        let mut file = std::fs::File::open(local).map_err(|e| Failure::Copy(format!("{}: {e}", local.display())))?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let quoted = format!("'{}'", path.replace('\'', r"'\''"));
        let script = format!(
            "mkdir -p \"$(dirname {quoted})\" && cat > {quoted}.part && chmod 755 {quoted}.part && mv {quoted}.part {quoted}"
        );
        let mut ssh = self.ssh();
        ssh.arg("--")
            .arg(&self.name)
            .arg(format!("sh -c '{}'", script.replace('\'', r"'\''")))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        let mut child = ssh.spawn().map_err(|e| Failure::NoSsh(e.to_string()))?;
        drop(ssh);
        let mut stdin = child.stdin.take().ok_or(Failure::Closed)?;
        let (said, reader) = self.listen(&mut child);
        let Some(id) = self.keep(Slot::Install, child) else { return Err(Failure::Closed) };
        // The bytes go from a thread of their own: a stalled `ssh` blocks
        // the write, and only a kill of it unblocks the write with an error.
        let sent = Arc::new(AtomicU64::new(0));
        let writer = {
            let (sent, events) = (sent.clone(), events.clone());
            std::thread::spawn(move || -> std::io::Result<()> {
                let mut buffer = vec![0u8; 256 * 1024];
                loop {
                    let read = file.read(&mut buffer)?;
                    if read == 0 {
                        return Ok(());
                    }
                    stdin.write_all(&buffer[..read])?;
                    let now = sent.fetch_add(read as u64, Ordering::AcqRel) + read as u64;
                    events.send(LinkEvent::Installing { sent: now, size });
                }
            })
        };
        let (mut seen, mut idle) = (0, Duration::ZERO);
        let status = loop {
            match self.exited(Slot::Install, id) {
                Some(Some(status)) => break Some(status),
                // Ended by the window letting go of the computer.
                None => break None,
                Some(None) => {}
            }
            std::thread::sleep(STATUS_SLICE);
            let now = sent.load(Ordering::Acquire);
            if now != seen {
                (seen, idle) = (now, Duration::ZERO);
            } else if !self.asking.load(Ordering::Acquire) {
                idle += STATUS_SLICE;
            }
            if idle >= self.stall {
                tracing::warn!(computer = %self.name, "the copy of molf-server stalled at {now} of {size} bytes");
                self.release(Slot::Install, id);
                let _ = writer.join();
                return Err(Failure::NoAnswer);
            }
        };
        let written = writer.join().unwrap_or_else(|_| Err(std::io::Error::other("the copy panicked")));
        if let Some(reader) = reader {
            let _ = reader.join();
        }
        let Some(status) = status else { return Err(Failure::Closed) };
        if status.success() && written.is_ok() && sent.load(Ordering::Acquire) == size {
            return Ok(());
        }
        if let Err(error) = written {
            tracing::debug!(computer = %self.name, "the copy of molf-server broke off: {error}");
        }
        let said = said.lock().unwrap().clone();
        Err(if said.is_empty() { Failure::Closed } else { Failure::Said(said) })
    }

    /// What `ssh` says goes to the log as it comes; the last of it is the
    /// reason when nothing else is.
    fn listen(&self, child: &mut std::process::Child) -> (Arc<Mutex<String>>, Option<std::thread::JoinHandle<()>>) {
        let said = Arc::new(Mutex::new(String::new()));
        let reader = child.stderr.take().map(|stderr| {
            let (said, name) = (said.clone(), self.name.clone());
            std::thread::spawn(move || {
                use std::io::BufRead as _;
                for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
                    tracing::info!(computer = %name, "ssh: {line}");
                    *said.lock().unwrap() = line;
                }
            })
        });
        (said, reader)
    }

    fn attempt(self: &Arc<Self>) -> Result<UnixStream, Outcome> {
        let failed = |error: std::io::Error| Outcome::Failed(Failure::Daemon(error.to_string()));
        let (ours, theirs) = UnixStream::pair().map_err(failed)?;
        let replace = self.replace.swap(false, std::sync::atomic::Ordering::AcqRel);
        let mut ssh = self.ssh();
        ssh.arg("--").arg(&self.name).arg(remote_command(env!("MOLF_BUILD"), replace));
        let into = theirs.try_clone().map_err(failed)?;
        ssh.stdin(std::process::Stdio::from(std::os::fd::OwnedFd::from(into)))
            .stdout(std::process::Stdio::from(std::os::fd::OwnedFd::from(theirs)))
            .stderr(std::process::Stdio::piped());
        let mut child = ssh.spawn().map_err(|e| Outcome::Failed(Failure::NoSsh(e.to_string())))?;
        // The command holds its copies of the other end: kept, they hide
        // `ssh` going away, and a refused sign-in waits out the status
        // line's minute instead of being heard at once.
        drop(ssh);
        let (said, reader) = self.listen(&mut child);
        // Kept before the wait, so that the window letting go of the
        // computer meanwhile ends it — and with it the wait.
        let Some(id) = self.keep(Slot::Connect, child) else { return Err(Outcome::Failed(Failure::Closed)) };
        let mut stream = ours;
        let status = match status_line(&mut stream, STATUS_WAIT, &self.asking) {
            Ok(status) => status,
            Err(error) => {
                let timed_out = matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut);
                // Done with either way: ended and waited for, so its last
                // words are through the pipe before they are taken.
                self.release(Slot::Connect, id);
                if let Some(reader) = reader {
                    let _ = reader.join();
                }
                let said = said.lock().unwrap().clone();
                tracing::debug!(computer = %self.name, "no status line: {error}");
                return Err(Outcome::Failed(match () {
                    _ if !said.is_empty() => Failure::Said(said),
                    _ if timed_out => Failure::NoAnswer,
                    _ => Failure::Closed,
                }));
            }
        };
        let refused = |outcome| {
            // Nothing more is wanted of this `ssh`.
            self.release(Slot::Connect, id);
            Err(outcome)
        };
        match status.get("status").and_then(|s| s.as_str()) {
            Some("ready") => {
                self.reap_when_done(id);
                Ok(stream)
            }
            Some("build_mismatch") => refused(Outcome::Refused(Refusal::OtherBuild {
                daemon: text(&status, "daemon"),
                this: text(&status, "proxy"),
                sessions: status.get("sessions").and_then(|n| n.as_u64()).map(|n| n as usize),
            })),
            Some("missing") => refused(Outcome::Refused(Refusal::ServerMissing {
                build: env!("MOLF_BUILD").to_string(),
                platform: text(&status, "platform"),
                path: text(&status, "path"),
            })),
            Some("failed") => {
                let log = Some(text(&status, "log")).filter(|log| !log.is_empty());
                refused(Outcome::Failed(Failure::ServerFailed(log)))
            }
            _ => {
                tracing::warn!(computer = %self.name, "the proxy said {status}");
                refused(Outcome::Failed(Failure::Unexpected))
            }
        }
    }
}

/// What runs over there, through whatever shell the account has: this
/// build's server, handed over to its proxy, from the first place that has
/// one (D202, D228) — the copy the window puts there, a Linux archive's
/// `~/.local/bin`, a Mac's `molf.app`, then `PATH`, where nix and packages
/// put it. A `molf-server` of another build is passed over: the window
/// would not understand it (D99). None — a line saying where the copy goes,
/// and on what. Plain `sh` (`dash` will do) whatever the login shell is,
/// and no single quote inside, so fish and csh pass it through untouched.
///
/// The known places are tried by name, `PATH` last: `ssh host cmd` reads no
/// profile, so Homebrew's, `~/.local/bin` and an app bundle are not on it.
fn remote_command(build: &str, replace: bool) -> String {
    let proxy = if replace { "proxy --replace" } else { "proxy" };
    let script = format!(
        r#"b="{build}"; c="$HOME/.molf/server/$b/molf-server"; for f in "$c" "$HOME/.local/bin/molf-server" "/Applications/molf.app/Contents/MacOS/molf-server" "$HOME/Applications/molf.app/Contents/MacOS/molf-server" "$(command -v molf-server 2>/dev/null)"; do if [ -n "$f" ] && [ -x "$f" ] && [ "$("$f" version 2>/dev/null)" = "$b" ]; then exec "$f" {proxy}; fi; done; printf '{{"status":"missing","platform":"%s","path":"%s"}}\n' "$(uname -sm)" "$c""#
    );
    // The script's own quotes are single ones only in printf's format,
    // which the outer single quotes cannot hold: they are closed and
    // reopened around a quoted one, the usual `'\''`.
    format!("sh -c '{}'", script.replace('\'', r"'\''"))
}

enum Outcome {
    Refused(Refusal),
    Failed(Failure),
}

fn text(status: &serde_json::Value, field: &str) -> String {
    status.get(field).and_then(|v| v.as_str()).unwrap_or_default().to_string()
}

/// The proxy's first line, a byte at a time: whatever follows it is the
/// protocol and must stay in the socket (D204). `wait` is counted only
/// while nobody is answering a question of `ssh`'s (`asking`): a person
/// typing a passphrase is not a computer out of reach.
fn status_line(stream: &mut UnixStream, wait: Duration, asking: &AtomicBool) -> std::io::Result<serde_json::Value> {
    use std::io::Read as _;
    let slice = STATUS_SLICE.min(wait);
    stream.set_read_timeout(Some(slice))?;
    let mut waited = Duration::ZERO;
    let mut line = Vec::new();
    let mut byte = [0u8];
    loop {
        // One byte: a timed-out read takes nothing from the stream.
        match stream.read_exact(&mut byte) {
            Ok(()) => {}
            Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                if !asking.load(std::sync::atomic::Ordering::Acquire) {
                    waited += slice;
                }
                if waited >= wait {
                    return Err(error);
                }
                continue;
            }
            Err(error) => return Err(error),
        }
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > 4096 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "no status line"));
        }
    }
    stream.set_read_timeout(None)?;
    serde_json::from_slice(&line).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

impl Backend for Remote {
    fn connect(&self, sender: Events) {
        let this = self.reach.clone();
        std::thread::Builder::new()
            .name("remote-connect".into())
            .spawn(move || match this.attempt() {
                Ok(stream) => {
                    let name = format!("molf-gui/{}", env!("CARGO_PKG_VERSION"));
                    let connection =
                        molf_client::over(stream, this.encoding, ClientHello::new(&name, Role::WindowAfar));
                    start_client(connection, &sender, Failure::Daemon);
                }
                Err(Outcome::Refused(refusal)) => {
                    sender.send(LinkEvent::Refused(refusal));
                }
                Err(Outcome::Failed(reason)) => {
                    sender.send(LinkEvent::Failed(reason));
                }
            })
            .expect("connect thread");
    }

    fn replace_next(&self) {
        self.reach.replace.store(true, std::sync::atomic::Ordering::Release);
    }

    fn asking(&self, open: bool) {
        self.reach.asking.store(open, std::sync::atomic::Ordering::Release);
    }

    fn install(&self, path: String, events: Events) {
        let this = self.reach.clone();
        std::thread::Builder::new()
            .name("remote-install".into())
            .spawn(move || {
                let outcome = this.put_server(&path, &events);
                events.send(LinkEvent::Installed(outcome));
            })
            .expect("install thread");
    }
}

/// What `uname -sm` says here: a server of this machine runs on a computer
/// that says the same (D212).
pub fn platform_here() -> Option<String> {
    let out = std::process::Command::new("uname").arg("-sm").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

impl Drop for Remote {
    /// The window let go of the computer: its line and its copy end here
    /// and now, and whatever its threads start after this is ended at once.
    /// The connection itself said goodbye already (`Link`'s drop).
    fn drop(&mut self) {
        let (connect, install) = {
            let mut children = self.reach.children.lock().unwrap();
            children.gone = true;
            (children.connect.take(), children.install.take())
        };
        connect.into_iter().chain(install).for_each(end);
    }
}

/// The variables of [`DESKTOP_VARS`] this process has: where it draws.
fn desktop() -> Vec<(String, String)> {
    DESKTOP_VARS.iter().filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?))).collect()
}

/// `molf-server` beside this executable: one delivery, one build (D99).
pub(crate) fn server_binary() -> std::io::Result<std::path::PathBuf> {
    let server = std::env::current_exe()?.with_file_name("molf-server");
    if server.is_file() {
        Ok(server)
    } else {
        Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{} is missing", server.display())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The command survives `sh -c` as one word and prints a status line
    /// a window can read when the server is not there.
    #[test]
    fn the_remote_command_says_where_the_server_was_looked_for() {
        let home = tempfile::tempdir().unwrap();
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(remote_command("abc123", false))
            .env("HOME", home.path())
            .output()
            .unwrap();
        let line = String::from_utf8(out.stdout).unwrap();
        let status: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(status["status"], "missing");
        assert!(status["path"].as_str().unwrap().ends_with(".molf/server/abc123/molf-server"));
        assert!(!status["platform"].as_str().unwrap().is_empty());
    }

    /// A `molf-server` of `build` at `path`: says its build, and what it
    /// was run as otherwise.
    fn server_at(path: &std::path::Path, build: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let script = format!("#!/bin/sh\nif [ \"$1\" = version ]; then echo {build}; else echo \"ran $0 $*\"; fi\n");
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What the far side prints for `remote_command`, with `home` as its
    /// `HOME` and `bin` first on a `PATH` that has nothing else of molf's.
    fn far_side(home: &std::path::Path, bin: &std::path::Path) -> String {
        let path = format!("{}:/usr/bin:/bin:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        // The test's own PATH may hold a real molf-server: it goes after a
        // shadow that is of no build.
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(remote_command("abc123", false))
            .env("HOME", home)
            .env("PATH", path)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    }

    /// Each place is found, in its order; another build is passed over;
    /// none is `missing` with the copy's place.
    #[test]
    fn the_server_is_looked_for_where_molf_is_installed() {
        let home = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let (h, b) = (home.path(), bin.path());
        // A shadow of no build first on PATH, so that a real one further on
        // is never what the test finds.
        server_at(&b.join("molf-server"), "zzz");
        assert!(far_side(h, b).contains("\"status\":\"missing\""));
        assert!(far_side(h, b).contains(".molf/server/abc123/molf-server"));

        server_at(&b.join("molf-server"), "abc123");
        assert_eq!(far_side(h, b).trim(), format!("ran {}/molf-server proxy", b.display()), "from PATH");

        let app = h.join("Applications/molf.app/Contents/MacOS/molf-server");
        server_at(&app, "abc123");
        assert_eq!(far_side(h, b).trim(), format!("ran {} proxy", app.display()), "an app before PATH");

        let local = h.join(".local/bin/molf-server");
        server_at(&local, "other");
        assert_eq!(far_side(h, b).trim(), format!("ran {} proxy", app.display()), "another build passed over");
        server_at(&local, "abc123");
        assert_eq!(far_side(h, b).trim(), format!("ran {} proxy", local.display()), "~/.local/bin before an app");

        let copy = h.join(".molf/server/abc123/molf-server");
        server_at(&copy, "abc123");
        assert_eq!(far_side(h, b).trim(), format!("ran {} proxy", copy.display()), "the window's copy first");
    }

    /// A stand-in for `ssh`: a script that ignores its arguments.
    fn fake_ssh(dir: &std::path::Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join("ssh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn remote(dir: &std::path::Path, body: &str, stall: Duration) -> Remote {
        let dirs = Dirs::new(dir.join("c"), dir.join("s"), dir.join("r"));
        Remote::with_program("devbox".into(), &dirs, Encoding::MessagePack, fake_ssh(dir, body), stall)
    }

    fn nothing_kept(remote: &Arc<Reach>) -> bool {
        let children = remote.children.lock().unwrap();
        children.connect.is_none() && children.install.is_none()
    }

    /// A copy that stops moving is given up, and its `ssh` is ended and
    /// waited for: Installing does not show for ever.
    #[test]
    fn a_stalled_copy_is_given_up() {
        let dir = tempfile::tempdir().unwrap();
        let remote = remote(dir.path(), "exec sleep 30", Duration::from_millis(500));
        let big = dir.path().join("molf-server");
        std::fs::write(&big, vec![0u8; 4 << 20]).unwrap();
        let events = Events { attempt: None, sender: unbounded().0 };
        let started = std::time::Instant::now();
        assert_eq!(remote.reach.put_file(&big, "/x/molf-server", &events), Err(Failure::NoAnswer));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(nothing_kept(&remote.reach));
    }

    /// A computer taken out of the window ends its copy and its attempt at
    /// once, not when they would have given up by themselves.
    #[test]
    fn what_a_computer_runs_ends_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let remote = remote(dir.path(), "exec sleep 30", Duration::from_secs(60));
        let big = dir.path().join("molf-server");
        std::fs::write(&big, vec![0u8; 4 << 20]).unwrap();
        let reach = remote.reach.clone();
        let copy = std::thread::spawn(move || {
            let events = Events { attempt: None, sender: unbounded().0 };
            reach.put_file(&big, "/x/molf-server", &events)
        });
        let reach = remote.reach.clone();
        let attempt =
            std::thread::spawn(move || reach.attempt().err().map(|outcome| matches!(outcome, Outcome::Failed(_))));
        std::thread::sleep(Duration::from_millis(500));
        let started = std::time::Instant::now();
        let reach = remote.reach.clone();
        drop(remote);
        assert_eq!(copy.join().unwrap(), Err(Failure::Closed));
        assert_eq!(attempt.join().unwrap(), Some(true));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(nothing_kept(&reach));
    }

    /// An `ssh` that fails is waited for — no zombie until the next try —
    /// and its own last words are the reason.
    #[test]
    fn a_failed_attempt_leaves_no_process_and_keeps_ssh_words() {
        let dir = tempfile::tempdir().unwrap();
        let remote = remote(
            dir.path(),
            "echo 'ssh: connect to host devbox port 22: Connection refused' >&2; exit 255",
            INSTALL_STALL,
        );
        let outcome = remote.reach.attempt().err().unwrap();
        assert!(matches!(
            outcome,
            Outcome::Failed(Failure::Said(said)) if said == "ssh: connect to host devbox port 22: Connection refused"
        ));
        assert!(nothing_kept(&remote.reach));
        let quiet = tempfile::tempdir().unwrap();
        let remote = super::tests::remote(quiet.path(), "exit 255", INSTALL_STALL);
        assert!(matches!(remote.reach.attempt().err().unwrap(), Outcome::Failed(Failure::Closed)));
    }

    /// molf there could not start its daemon: the reason is that, with
    /// where its log is there — not "no answer" (RM5).
    #[test]
    fn a_daemon_that_could_not_start_there_names_its_log() {
        let dir = tempfile::tempdir().unwrap();
        let remote = remote(
            dir.path(),
            r#"echo '{"status":"failed","log":"/home/u/.local/state/molf/daemon.log"}'"#,
            INSTALL_STALL,
        );
        let failure = match remote.reach.attempt().err().unwrap() {
            Outcome::Failed(failure) => failure,
            Outcome::Refused(refusal) => panic!("{refusal:?}"),
        };
        assert_eq!(failure, Failure::ServerFailed(Some("/home/u/.local/state/molf/daemon.log".into())));
        assert!(failure.describe().contains("/home/u/.local/state/molf/daemon.log"));
        let quiet = tempfile::tempdir().unwrap();
        let remote = super::tests::remote(quiet.path(), r#"echo '{"status":"failed"}'"#, INSTALL_STALL);
        assert!(matches!(remote.reach.attempt().err().unwrap(), Outcome::Failed(Failure::ServerFailed(None))));
    }

    /// The wait for the status line stands still while a question is
    /// open, and runs out once none is.
    #[test]
    fn the_status_wait_pauses_while_a_question_is_open() {
        use std::io::Write as _;
        let wait = Duration::from_millis(300);
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        let asking = AtomicBool::new(true);
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(900));
            theirs.write_all(b"{\"status\":\"ready\"}\n").unwrap();
            theirs
        });
        let status = status_line(&mut ours, wait, &asking).expect("not out of time while asked");
        assert_eq!(status["status"], "ready");
        let _theirs = writer.join().unwrap();
        asking.store(false, std::sync::atomic::Ordering::Release);
        let started = std::time::Instant::now();
        assert!(status_line(&mut ours, wait, &asking).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
