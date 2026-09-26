//! A real daemon for the phone's scenarios: `molf --daemon` on
//! directories of its own under `target/mobile-live`, with the network on
//! a fixed loopback port the emulator reaches as `10.0.2.2`, and a local
//! client that does what the window would.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_client::{Client, Event};
use molf_platform::Dirs;
use molf_proto::{Call, CallResult, Encoding, InputEvent, KeyAction, KeyInput, PairingClosedReason, SessionInfo, Spawn, Update, WirePath};

const ANSWER: Duration = Duration::from_secs(10);
const PAIRING_WAIT: Duration = Duration::from_secs(90);

pub struct Daemon {
    pub dirs: Dirs,
    binary: PathBuf,
    root: PathBuf,
    port: u16,
}

impl Daemon {
    /// Builds `molf` and `molf-hook`, then starts a daemon on fresh
    /// directories.
    pub fn start(workspace: &Path, out: &Path) -> Result<Self, String> {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let built = Command::new(&cargo)
            .current_dir(workspace)
            .args(["build", "-q", "-p", "molf", "-p", "molf-hook"])
            .status()
            .map_err(|e| e.to_string())?;
        if !built.success() {
            return Err("molf did not build".into());
        }
        let binary = super::target_dir(workspace).join("debug").join("molf");
        let root = out.join(format!("daemon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // The runtime directory under /tmp whatever `target` is: a unix
        // socket path is capped near 108 bytes, and a workspace under a deep
        // home does not fit.
        let runtime = PathBuf::from(format!("/tmp/molf-mobile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&runtime);
        let dirs = Dirs::new(root.join("config"), root.join("state"), runtime);
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
            .map_err(|e| e.to_string())?;
        let daemon = Self { dirs, binary, root, port };
        daemon.write_config()?;
        daemon.spawn()?;
        Ok(daemon)
    }

    /// The same directories again: the same key, devices and port.
    pub fn start_again(previous: Daemon) -> Result<Self, String> {
        previous.spawn()?;
        Ok(previous)
    }

    fn write_config(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dirs.config).map_err(|e| e.to_string())?;
        std::fs::write(
            self.dirs.daemon_file(),
            format!(
                r#"{{ "tray": false, "remote": {{ "enabled": true, "listen": ["127.0.0.1:{}"] }} }}"#,
                self.port
            ),
        )
        .map_err(|e| e.to_string())
    }

    fn spawn(&self) -> Result<(), String> {
        let status = Command::new(&self.binary)
            .arg("--daemon")
            .args(self.dirs.as_args())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("molf --daemon: {e}"))?;
        if !status.success() {
            return Err("molf --daemon did not start".into());
        }
        eprintln!("==> daemon on {} (port {})", self.root.display(), self.port);
        Ok(())
    }

    /// A folder for sessions, under the daemon's root.
    pub fn folder(&self) -> PathBuf {
        let folder = self.root.join("work");
        let _ = std::fs::create_dir_all(&folder);
        folder
    }

    pub fn connect(&self) -> Result<Desk, String> {
        let never = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(20);
        let connected = loop {
            match molf_client::connect(&self.dirs.socket(), Encoding::MessagePack, "mobile-live") {
                Ok(connected) => break connected,
                Err(error) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100));
                    let _ = error;
                }
                Err(error) => return Err(format!("no daemon: {error}")),
            }
        };
        let _ = never;
        let (framed, hello) = connected;
        let (tx, rx) = channel();
        let client = Client::start(framed, hello, Box::new(move |event| {
            let _ = tx.send(event);
        }))
        .map_err(|e| e.to_string())?;
        Ok(Desk { client, events: rx })
    }

    pub fn stop(&self) -> Result<(), String> {
        let status = Command::new(&self.binary)
            .arg("--stop")
            .args(self.dirs.as_args())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("molf --stop: {e}"))?;
        if !status.success() {
            return Err("molf --stop failed".into());
        }
        Ok(())
    }
}

/// The window's kind of client.
pub struct Desk {
    client: Arc<Client>,
    events: Receiver<Event>,
}

impl Desk {
    fn call(&self, call: Call) -> Result<CallResult, String> {
        match self.client.call_blocking(call, ANSWER) {
            CallResult::Error(error) => Err(error.to_string()),
            other => Ok(other),
        }
    }

    pub fn subscribe(&self) -> Result<(), String> {
        self.call(Call::SubscribeSessions).map(drop)
    }

    pub fn open_pairing(&self) -> Result<String, String> {
        match self.call(Call::OpenPairing)? {
            CallResult::PairingOpened { link, .. } => Ok(link),
            other => Err(format!("OpenPairing answered {other:?}")),
        }
    }

    pub fn devices(&self) -> Result<usize, String> {
        match self.call(Call::ListDevices)? {
            CallResult::Devices { devices } => Ok(devices.len()),
            other => Err(format!("ListDevices answered {other:?}")),
        }
    }

    pub fn wait_for_pairing(&self, expected: PairingClosedReason) -> Result<(), String> {
        let deadline = Instant::now() + PAIRING_WAIT;
        while Instant::now() < deadline {
            match self.events.recv_timeout(Duration::from_millis(200)) {
                Ok(Event::Update(update)) => {
                    if let Update::PairingClosed { reason } = *update {
                        return if reason == expected {
                            Ok(())
                        } else {
                            Err(format!("pairing closed with {reason:?}"))
                        };
                    }
                }
                Ok(Event::Closed { .. }) => return Err("the daemon went away".into()),
                Err(_) => {}
            }
        }
        Err("the phone did not pair in time".into())
    }

    pub fn spawn(&self, folder: &Path, name: Option<&str>) -> Result<SessionInfo, String> {
        let spawn = Spawn {
            cwd: WirePath::new(folder),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            name: name.map(str::to_string),
            colors: None,
            palette: None,
        };
        match self.call(Call::Spawn(spawn))? {
            CallResult::Spawned { session } => Ok(session),
            other => Err(format!("Spawn answered {other:?}")),
        }
    }

    pub fn type_line(&self, session: &SessionInfo, line: &str) -> Result<(), String> {
        self.client.input(session.id, session.incarnation, InputEvent::Text { text: line.to_string() });
        self.client.input(
            session.id,
            session.incarnation,
            InputEvent::Key(KeyInput { key: "enter".into(), mods: 0, text: None, action: KeyAction::Press }),
        );
        Ok(())
    }

    pub fn close(self) {
        drop(self.client);
    }
}
