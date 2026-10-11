//! The window's line to the daemon (DM1, PR16, A7).
//!
//! Everything that may wait — finding the daemon, starting one, the socket —
//! happens off the GPUI thread. What comes back travels through one
//! `futures` channel, which is what wakes GPUI: a foreign thread never touches
//! an entity, it only sends (A7). Answers to calls travel through the same
//! channel as the daemon's news, so the window takes them in the order the
//! daemon sent them.

use std::{
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use molf_client::{Client, Event};
use molf_platform::Dirs;
use std::path::PathBuf;

use molf_proto::{Call, CallError, CallResult, Encoding, Machine, Os, ProtocolError, ServerHello, Update, WirePath};

/// How long after a lost connection the next attempt is made (PR16). A
/// daemon that crashed is started again; one that was told to stop is not.
pub const RECONNECT_AFTER: Duration = Duration::from_secs(1);

pub enum LinkEvent {
    /// Connected. The client is what terminals talk to directly — input and
    /// screens; a stand-in daemon in the tests has none. The facts are what
    /// the daemon's hello said of its machine.
    Connected(Option<Arc<Client>>, Box<Facts>),
    /// Could not connect or start a daemon; the reason is a diagnostic.
    Failed(String),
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
}

/// What the daemon said of the machine it runs on (plan/remote.md, step 4).
/// The window used to read these from its own machine; for a daemon on
/// another one they are wrong — its home, its host name, its shells.
#[derive(Debug, Clone)]
pub struct Facts {
    /// Canonical, as session folders are: what `~` stands for.
    pub home: Option<PathBuf>,
    pub machine: Machine,
}

impl Facts {
    /// Before any daemon has answered: this machine, where the daemon the
    /// window starts will run. Nothing is spawned before the hello, so
    /// these stand only for what the window shows while it connects.
    pub fn here(dirs: &Dirs) -> Self {
        Facts {
            home: dirs.home.clone(),
            machine: Machine {
                host: molf_platform::host::name().to_string(),
                os: match molf_platform::Platform::current() {
                    molf_platform::Platform::Linux => Os::Linux,
                    molf_platform::Platform::MacOs => Os::Macos,
                },
                daemon_file: WirePath::new(dirs.daemon_file()),
                shells: Vec::new(),
                login_shell: String::new(),
            },
        }
    }

    pub fn of(hello: &ServerHello) -> Self {
        Facts { home: hello.home.as_ref().map(|home| home.as_path().to_path_buf()), machine: hello.machine.clone() }
    }
}

/// Where the window's calls go: the daemon behind its socket, or, in layer 2
/// of the tests (TS2), a stand-in that answers in the same way.
pub trait Backend: 'static {
    /// Connect in the background, starting a daemon if `start` allows it.
    /// The outcome and every update after it arrive through `events`.
    fn connect(&self, start: bool, events: UnboundedSender<LinkEvent>);
    /// A call whose answer is handed to `reply` after every update sent
    /// before it.
    fn request(&self, call: Call, reply: Box<dyn FnOnce(CallResult) + Send>);
}

pub struct Link {
    backend: Box<dyn Backend>,
    sender: UnboundedSender<LinkEvent>,
}

impl Link {
    pub fn new(backend: Box<dyn Backend>) -> (Self, UnboundedReceiver<LinkEvent>) {
        let (sender, receiver) = unbounded();
        (Self { backend, sender }, receiver)
    }

    /// Connects in the background. After an explicit Shutdown nothing starts
    /// the daemon: the person stopped the service, and a window that was
    /// merely left open must not undo that (PR16).
    pub fn connect(&self, start: bool) {
        self.backend.connect(start, self.sender.clone());
    }

    /// A call whose answer arrives through the same channel as the updates.
    /// An answer that travelled its own way could be overtaken by an update
    /// sent after it — a screen after an `Attach`, a removal after a `Spawn` —
    /// and then be taken in against a newer picture.
    pub fn request(&self, call: Call, token: u64) {
        let sender = self.sender.clone();
        self.backend.request(
            call,
            Box::new(move |result| {
                let _ = sender.unbounded_send(LinkEvent::Reply { token, result });
            }),
        );
    }
}

/// The daemon behind its socket (DM1).
pub struct Daemon {
    dirs: Dirs,
    encoding: Encoding,
    /// Set by the connecting thread before it says it connected.
    client: Arc<Mutex<Option<Arc<Client>>>>,
}

impl Daemon {
    pub fn new(dirs: Dirs, encoding: Encoding) -> Self {
        Self { dirs, encoding, client: Arc::default() }
    }
}

impl Backend for Daemon {
    fn connect(&self, start: bool, sender: UnboundedSender<LinkEvent>) {
        let (dirs, encoding, slot) = (self.dirs.clone(), self.encoding, self.client.clone());
        std::thread::Builder::new()
            .name("daemon-connect".into())
            .spawn(move || {
                let name = format!("molf-gui/{}", env!("CARGO_PKG_VERSION"));
                let connection = if start {
                    // Nothing in the window gives up on a daemon that is
                    // starting: a machine under load takes what it takes
                    // (DM1, D66), and the window says it is connecting.
                    let never = AtomicBool::new(false);
                    molf_client::connect_or_start(&dirs.socket(), encoding, &name, || spawn_daemon(&dirs), &never)
                        // A daemon that cannot start says why in its log.
                        .map_err(|error| {
                            ProtocolError::Io(std::io::Error::other(format!(
                                "{error}; see {}",
                                dirs.daemon_log().display()
                            )))
                        })
                } else {
                    molf_client::connect(&dirs.socket(), encoding, &name)
                };
                let events = sender.clone();
                // The connection's thread starts inside `Client::start` and
                // may hear the socket close before `Connected` is sent from
                // here. A `Closed` ahead of its `Connected` would leave the
                // window holding a dead client as if it were the live one:
                // the thread's news waits at this gate until `Connected` is
                // out.
                let gate = Arc::new(Mutex::new(()));
                let held = gate.lock().unwrap();
                let reader_gate = gate.clone();
                let started = connection.and_then(|(framed, hello)| {
                    let facts = Facts::of(&hello);
                    Client::start(
                        framed,
                        hello,
                        Box::new(move |event| {
                            let _order = reader_gate.lock().unwrap();
                            let _ = events.unbounded_send(match event {
                                Event::Update(update) => LinkEvent::Update(*update),
                                Event::Closed { intended } => LinkEvent::Closed { intended },
                            });
                        }),
                    )
                    .map(|client| (client, facts))
                });
                let _ = sender.unbounded_send(match started {
                    Ok((client, facts)) => {
                        *slot.lock().unwrap() = Some(client.clone());
                        LinkEvent::Connected(Some(client), Box::new(facts))
                    }
                    Err(error) => LinkEvent::Failed(error.to_string()),
                });
                drop(held);
            })
            .expect("connect thread");
    }

    fn request(&self, call: Call, reply: Box<dyn FnOnce(CallResult) + Send>) {
        match self.client.lock().unwrap().clone() {
            Some(client) => client.request_with(call, reply),
            None => reply(CallResult::Error(CallError::failed("not connected"))),
        }
    }
}

/// The daemon is `molf-server daemon` from beside this executable (D202),
/// with the directories this process was given, so both look at the same
/// files (A1). Started unconditionally; the lock sorts out on the daemon's
/// side which of several started at once gets to serve (DM2).
pub(crate) fn spawn_daemon(dirs: &Dirs) -> std::io::Result<()> {
    std::process::Command::new(server_binary()?)
        .arg("daemon")
        .args(dirs.as_args())
        .stdin(std::process::Stdio::null())
        .spawn()
        // The child forks and its parent half exits at once; waiting for it
        // leaves no zombie behind.
        .and_then(|mut child| child.wait())
        .map(drop)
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
