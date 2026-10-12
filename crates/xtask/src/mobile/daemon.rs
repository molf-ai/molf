//! A real daemon for the phone's scenarios: `molf-server daemon` on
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
use molf_proto::{
    Call, CallResult, Encoding, InputEvent, KeyAction, KeyInput, PairingClosedReason, SessionInfo, Spawn, Update,
    WirePath,
};

const ANSWER: Duration = Duration::from_secs(10);
const PAIRING_WAIT: Duration = Duration::from_secs(90);

pub struct Daemon {
    pub dirs: Dirs,
    binary: PathBuf,
    root: PathBuf,
    port: u16,
    /// What the daemon's environment gets on top of ours: the stand-in
    /// agent's directory on `PATH`, its gate.
    env: Vec<(String, String)>,
    /// What the computer calls itself in its `daemon.json` (D218); the
    /// host's name without one.
    name: Option<String>,
}

impl Daemon {
    /// Builds `molf-server`, then starts a daemon on fresh
    /// directories.
    pub fn start(workspace: &Path, out: &Path) -> Result<Self, String> {
        Self::start_with(workspace, out, Vec::new())
    }

    /// As `start`, with `env` added to the daemon's environment — and so
    /// to every shell it starts.
    pub fn start_with(workspace: &Path, out: &Path, env: Vec<(String, String)>) -> Result<Self, String> {
        Self::start_as(workspace, out, env, None)
    }

    /// As `start`, a computer that calls itself `name` (D218): a second
    /// daemon on the same machine is told apart from the first by it, as
    /// two computers are.
    pub fn start_named(workspace: &Path, out: &Path, name: &str) -> Result<Self, String> {
        Self::start_as(workspace, out, Vec::new(), Some(name.to_string()))
    }

    fn start_as(
        workspace: &Path,
        out: &Path,
        env: Vec<(String, String)>,
        name: Option<String>,
    ) -> Result<Self, String> {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let built = Command::new(&cargo)
            .current_dir(workspace)
            .args(["build", "-q", "-p", "molf-server"])
            .status()
            .map_err(|e| e.to_string())?;
        if !built.success() {
            return Err("molf-server did not build".into());
        }
        let binary = super::target_dir(workspace).join("debug").join("molf-server");
        // A second daemon in the same run — a second computer for the
        // phone — gets directories of its own.
        static STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let tag = match STARTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
            0 => std::process::id().to_string(),
            n => format!("{}-{n}", std::process::id()),
        };
        let root = out.join(format!("daemon-{tag}"));
        let _ = std::fs::remove_dir_all(&root);
        // The runtime directory under /tmp whatever `target` is: a unix
        // socket path is capped near 108 bytes, and a workspace under a deep
        // home does not fit.
        let runtime = PathBuf::from(format!("/tmp/molf-mobile-{tag}"));
        let _ = std::fs::remove_dir_all(&runtime);
        let dirs = Dirs::new(root.join("config"), root.join("state"), runtime);
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
            .map_err(|e| e.to_string())?;
        let daemon = Self { dirs, binary, root, port, env, name };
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
        self.write_config_with("", false)
    }

    fn write_config_with(&self, extra_keys: &str, voice: bool) -> Result<(), String> {
        std::fs::create_dir_all(&self.dirs.config).map_err(|e| e.to_string())?;
        let mobile = if extra_keys.is_empty() {
            String::new()
        } else {
            format!(r#", "mobile": {{ "extra_keys": {extra_keys} }}"#)
        };
        let name = self.name.as_ref().map(|name| format!(r#", "name": "{name}""#)).unwrap_or_default();
        std::fs::write(
            self.dirs.daemon_file(),
            format!(
                r#"{{ "tray": false, "net": {{ "enabled": true, "listen": ["127.0.0.1:{}"] }}, "voice": {{ "enabled": {voice} }}{mobile}{name} }}"#,
                self.port
            ),
        )
        .map_err(|e| e.to_string())
    }

    /// `mobile.extra_keys` in daemon.json, rewritten live; empty puts the
    /// default back.
    pub fn set_extra_keys(&self, rows: &str) -> Result<(), String> {
        self.write_config_with(rows, false)
    }

    /// `voice.enabled` in daemon.json, rewritten live (V8).
    pub fn set_voice(&self, enabled: bool) -> Result<(), String> {
        self.write_config_with("", enabled)
    }

    /// The person's shell with `env` exported after the profile: a shell
    /// script that puts the exports in front of the command it is asked to
    /// run. Written once per daemon, under its root.
    fn login_shell(&self) -> Result<PathBuf, String> {
        let real = std::env::var("SHELL").ok().filter(|s| s.starts_with('/')).unwrap_or_else(|| "/bin/sh".into());
        let prefix: String = self
            .env
            .iter()
            .map(|(name, value)| format!("export {name}='{}'; ", value.replace('\'', r"'\''")))
            .collect();
        let script = format!(
            "#!/bin/sh\nn=$#; i=0\nfor arg do\n  shift; i=$((i + 1))\n  if [ \"$i\" -eq \"$n\" ]; then set -- \"$@\" {}\"$arg\"; else set -- \"$@\" \"$arg\"; fi\ndone\nexec {real} \"$@\"\n",
            shell_word(&prefix)
        );
        let path = self.root.join("login-shell");
        std::fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        std::fs::write(&path, script).map_err(|e| e.to_string())?;
        let mut permissions = std::fs::metadata(&path).map_err(|e| e.to_string())?.permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
        std::fs::set_permissions(&path, permissions).map_err(|e| e.to_string())?;
        Ok(path)
    }

    fn spawn(&self) -> Result<(), String> {
        let status = Command::new(&self.binary)
            .arg("daemon")
            .args(self.dirs.as_args())
            .envs(self.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            // The daemon's sessions get the login shell's environment, not
            // the daemon's (D208): the stand-ins go through a login shell
            // of the run's own, as `live::login_shell` does for the window.
            .env("SHELL", self.login_shell()?)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("molf-server daemon: {e}"))?;
        if !status.success() {
            return Err("molf-server daemon did not start".into());
        }
        eprintln!("==> daemon on {} (port {})", self.root.display(), self.port);
        Ok(())
    }

    /// How many lines of the daemon's log say `needle`.
    pub fn log_count(&self, needle: &str) -> Result<usize, String> {
        let log = std::fs::read_to_string(self.dirs.daemon_log()).map_err(|e| e.to_string())?;
        Ok(log.lines().filter(|line| line.contains(needle)).count())
    }

    /// Waits until the log says `needle` at least `at_least` times.
    pub fn wait_for_log(&self, needle: &str, at_least: usize) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if self.log_count(needle)? >= at_least {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Err(format!("the daemon's log did not say {needle:?} {at_least} times"))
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
            match molf_client::connect(
                &self.dirs.socket(),
                Encoding::MessagePack,
                molf_proto::ClientHello::window("mobile-live"),
            ) {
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
        let client = Client::start(
            framed,
            hello,
            Box::new(move |event| {
                let _ = tx.send(event);
            }),
        )
        .map_err(|e| e.to_string())?;
        Ok(Desk { client, events: rx })
    }

    pub fn stop(&self) -> Result<(), String> {
        let status = Command::new(&self.binary)
            .arg("stop")
            .args(self.dirs.as_args())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("molf-server stop: {e}"))?;
        if !status.success() {
            return Err("molf-server stop failed".into());
        }
        Ok(())
    }
}

/// A scenario that failed returns early, past its `stop`: the daemon is
/// stopped here all the same. With `net.enabled` it never leaves by
/// itself (MB11), and every failed run left one behind — dozens of them
/// were found running. A second `stop` after the scenario's own finds no
/// daemon and changes nothing.
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.stop();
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
                    if let Update::PairingClosed { reason, .. } = *update {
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

    /// The window's showing at 80×24 (MB3).
    pub fn attach(&self, session: &SessionInfo) -> Result<(), String> {
        self.call(Call::Attach {
            session: session.id,
            cols: 80,
            rows: 24,
            interval_ms: None,
            observer: false,
            overscan: 0,
        })
        .map(drop)
    }

    pub fn sessions(&self) -> Result<Vec<SessionInfo>, String> {
        match self.call(Call::ListSessions)? {
            CallResult::Sessions { sessions } => Ok(sessions),
            other => Err(format!("ListSessions answered {other:?}")),
        }
    }

    /// Polls the list until `accept` says yes, thirty seconds at most.
    pub fn wait_for_sessions(
        &self,
        what: &str,
        accept: impl Fn(&[SessionInfo]) -> bool,
    ) -> Result<Vec<SessionInfo>, String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut last = Vec::new();
        while Instant::now() < deadline {
            last = self.sessions()?;
            if accept(&last) {
                return Ok(last);
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Err(format!(
            "{what}; the list stayed {:?}",
            last.iter().map(|s| (&s.name, s.pinned, s.agent.is_some())).collect::<Vec<_>>()
        ))
    }

    pub fn size_of(&self, session: &SessionInfo) -> Result<(u16, u16), String> {
        match self.call(Call::ListSessions)? {
            CallResult::Sessions { sessions } => sessions
                .iter()
                .find(|s| s.id == session.id)
                .map(|s| (s.cols, s.rows))
                .ok_or_else(|| "the session is gone".into()),
            other => Err(format!("ListSessions answered {other:?}")),
        }
    }

    pub fn wait_for_size(&self, session: &SessionInfo, expected: (u16, u16)) -> Result<(u16, u16), String> {
        self.wait_until_size(session, |size| size == expected)
    }

    pub fn wait_until_size(
        &self,
        session: &SessionInfo,
        accept: impl Fn((u16, u16)) -> bool,
    ) -> Result<(u16, u16), String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut last = (0, 0);
        while Instant::now() < deadline {
            last = self.size_of(session)?;
            if accept(last) {
                return Ok(last);
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Err(format!("the pty stayed at {last:?}"))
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

/// `text` as one single-quoted shell word.
fn shell_word(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}
