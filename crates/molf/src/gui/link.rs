//! The window's line to the daemon (DM1, PR16, A7).
//!
//! Everything that may wait — finding the daemon, starting one, the socket —
//! happens off the GPUI thread. What comes back travels through one
//! `futures` channel, which is what wakes GPUI: a foreign thread never touches
//! an entity, it only sends (A7).

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use molf_client::{Client, Event};
use molf_proto::{Encoding, ProtocolError, Update};
use molf_platform::Dirs;

/// What this window can do with what the daemon sends (PR5).
pub const CAPABILITIES: &[&str] = molf_proto::CAPABILITIES;

/// How long after a lost connection the next attempt is made (PR16). A
/// daemon that crashed is started again; one that was told to stop is not.
pub const RECONNECT_AFTER: Duration = Duration::from_secs(1);

pub enum LinkEvent {
    Connected(Arc<Client>),
    /// Could not connect or start a daemon; the reason is a diagnostic.
    Failed(String),
    Update(Update),
    /// The answer to a call made with [`Link::request`], in its place among
    /// the updates.
    Reply { token: u64, result: molf_proto::CallResult },
    Closed { intended: bool },
}

pub struct Link {
    dirs: Dirs,
    encoding: Encoding,
    sender: UnboundedSender<LinkEvent>,
    /// Ends the wait for a daemon that is taking its time to start (DM1).
    cancel: Arc<AtomicBool>,
}

impl Link {
    pub fn new(dirs: Dirs, encoding: Encoding) -> (Self, UnboundedReceiver<LinkEvent>) {
        let (sender, receiver) = unbounded();
        (Self { dirs, encoding, sender, cancel: Arc::new(AtomicBool::new(false)) }, receiver)
    }

    /// Connects in the background, starting a daemon if `start` allows it.
    /// After an explicit Shutdown it does not: the person stopped the service,
    /// and a window that was merely left open must not undo that (PR16).
    pub fn connect(&self, start: bool) {
        let (dirs, encoding, sender) = (self.dirs.clone(), self.encoding, self.sender.clone());
        let cancel = self.cancel.clone();
        cancel.store(false, Ordering::Release);
        std::thread::Builder::new()
            .name("daemon-connect".into())
            .spawn(move || {
                let name = format!("molf-gui/{}", env!("CARGO_PKG_VERSION"));
                let connection = if start {
                    molf_client::connect_or_start(&dirs.socket(), encoding, &name, CAPABILITIES, || spawn_daemon(&dirs), &cancel)
                        // A daemon that cannot start says why in its log.
                        .map_err(|error| {
                            ProtocolError::Io(std::io::Error::other(format!("{error}; see {}", dirs.daemon_log().display())))
                        })
                } else {
                    molf_client::connect(&dirs.socket(), encoding, &name, CAPABILITIES)
                };
                let events = sender.clone();
                let started = connection.and_then(|(framed, hello)| {
                    Client::start(
                        framed,
                        hello,
                        Box::new(move |event| {
                            let _ = events.unbounded_send(match event {
                                Event::Update(update) => LinkEvent::Update(update),
                                Event::Closed { intended } => LinkEvent::Closed { intended },
                            });
                        }),
                    )
                });
                let _ = sender.unbounded_send(match started {
                    Ok(client) => LinkEvent::Connected(client),
                    Err(error) => LinkEvent::Failed(error.to_string()),
                });
            })
            .expect("connect thread");
    }

    /// A call whose answer arrives through the same channel as the updates,
    /// in the order the daemon sent them. An answer that travelled its own
    /// way could be overtaken by an update sent after it — a screen after an
    /// `Attach` — and then overwrite that update with an older picture.
    pub fn request(&self, client: &Client, call: molf_proto::Call, token: u64) {
        let sender = self.sender.clone();
        client.request_with(call, move |result| {
            let _ = sender.unbounded_send(LinkEvent::Reply { token, result });
        });
    }
}

/// The daemon is this executable with `--daemon` and the directories this
/// process was given, so both look at the same files (A1). Started
/// unconditionally; the lock sorts out on the daemon's side which of several
/// started at once gets to serve (DM2).
fn spawn_daemon(dirs: &Dirs) -> std::io::Result<()> {
    std::process::Command::new(std::env::current_exe()?)
        .arg("--daemon")
        .args(dirs.as_args())
        .stdin(std::process::Stdio::null())
        .spawn()
        // The child forks and its parent half exits at once; waiting for it
        // leaves no zombie behind.
        .and_then(|mut child| child.wait())
        .map(drop)
}
