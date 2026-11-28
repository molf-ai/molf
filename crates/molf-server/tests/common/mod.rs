//! A daemon of the test's own, in this process, on its own directories:
//! two tests adopting each other's sessions is not a test.

#![allow(dead_code)]

#[cfg(unix)]
pub mod link;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_client::{Client, Event, ScreenReplica};
use molf_platform::Dirs;
use molf_proto::*;
use molf_server::{InProcess, Timing};

pub const WAIT: Duration = Duration::from_secs(10);

pub struct Daemon {
    pub hub: InProcess,
    pub dirs: Dirs,
    pub _temp: tempfile::TempDir,
}

/// A unix socket path is capped near 108 bytes, so the runtime directory goes
/// under `/tmp` whatever `TMPDIR` says; on Windows the temporary directory
/// of the profile is short enough.
pub fn start() -> Daemon {
    start_in(temp_dir("molf-t"))
}

/// A fresh directory for one test, where a socket path fits.
pub fn temp_dir(prefix: &str) -> tempfile::TempDir {
    #[cfg(unix)]
    return tempfile::Builder::new().prefix(prefix).tempdir_in("/tmp").expect("temp dir");
    #[cfg(windows)]
    tempfile::Builder::new().prefix(prefix).tempdir().expect("temp dir")
}

/// The folder most tests start their sessions in: `/tmp`, the temporary
/// directory on Windows — canonical, as session folders are.
pub fn tmp() -> PathBuf {
    #[cfg(unix)]
    return PathBuf::from("/tmp");
    #[cfg(windows)]
    molf_platform::system::canonical(std::env::temp_dir()).expect("a temp dir")
}

/// The POSIX shell the tests script their sessions with: `/bin/sh`, and on
/// Windows Git Bash's — the stand has Git for Windows (TS11), and the tests
/// are about the daemon, not about which shell talks to it.
pub fn sh() -> &'static str {
    #[cfg(unix)]
    return "/bin/sh";
    #[cfg(windows)]
    {
        static SH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        SH.get_or_init(|| git_tool("bin\\sh.exe"))
    }
}

/// A path as the test shell reads it: as it is on Unix; with forward
/// slashes on Windows, where Git Bash takes a backslash for an escape.
pub fn sh_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// A program of the POSIX userland by name: on the `PATH` on Unix, from
/// Git for Windows' `usr\bin` on Windows.
pub fn tool(name: &str) -> String {
    #[cfg(unix)]
    return name.to_string();
    #[cfg(windows)]
    git_tool(&format!("usr\\bin\\{name}.exe"))
}

#[cfg(windows)]
fn git_tool(relative: &str) -> String {
    let root = std::env::var_os("ProgramFiles").map_or_else(|| PathBuf::from("C:\\Program Files"), PathBuf::from);
    let path = root.join("Git").join(relative);
    assert!(path.is_file(), "{} is missing: the tests need Git for Windows", path.display());
    path.to_string_lossy().into_owned()
}

/// `sessions.restore: false` in the daemon.json of `dirs`: a stop ends the
/// sessions for good — for tests about that end.
pub fn forget_sessions(dirs: &Dirs) {
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(dirs.daemon_file(), r#"{ "sessions": { "restore": false } }"#).unwrap();
}

/// A daemon whose stop ends its sessions for good (`forget_sessions`).
pub fn start_forgetting() -> Daemon {
    let temp = temp_dir("molf-t");
    forget_sessions(&dirs_in(temp.path()));
    start_in(temp)
}

/// The directories a daemon in `root` runs on.
pub fn dirs_in(root: &Path) -> Dirs {
    Dirs::new(root.join("config"), root.join("state"), root.join("run"))
}

pub fn start_in(temp: tempfile::TempDir) -> Daemon {
    start_timed_in(temp, Timing::default())
}

/// With the waits a test shortens (`molf_server::Timing`).
pub fn start_timed(timing: Timing) -> Daemon {
    start_timed_in(temp_dir("molf-t"), timing)
}

/// The `molf-hold` a daemon in this process starts its sessions under:
/// beside `molf-server` in the target folder, where the binary tests'
/// daemon finds it too.
pub fn holder() -> PathBuf {
    molf_hold::built_for_tests()
}

pub fn start_timed_in(temp: tempfile::TempDir, timing: Timing) -> Daemon {
    let dirs = dirs_in(temp.path());
    let hub = molf_server::run_in_process_with(dirs.clone(), holder(), Box::new(molf_server::SystemAddresses), timing)
        .expect("daemon");
    Daemon { hub, dirs, _temp: temp }
}

impl Daemon {
    pub fn into_temp(self) -> tempfile::TempDir {
        self._temp
    }
}

pub struct Peer {
    pub client: Arc<Client>,
    pub events: Receiver<Event>,
    /// Updates already taken off the channel while waiting for another one.
    seen: Mutex<Vec<Update>>,
}

pub fn connect(daemon: &Daemon) -> Peer {
    connect_as(daemon, Encoding::MessagePack)
}

pub fn connect_as(daemon: &Daemon, encoding: Encoding) -> Peer {
    let connected = molf_client::connect(&daemon.dirs.socket(), encoding, molf_proto::ClientHello::window("test"))
        .expect("connect");
    peer(connected)
}

/// A window on another machine, as `molf-server proxy` would carry it
/// (D206): the proxy only pipes bytes, so the unix socket itself stands in.
pub fn connect_afar(daemon: &Daemon) -> Peer {
    let stream = molf_platform::socket::UnixStream::connect(daemon.dirs.socket()).expect("socket");
    peer(
        molf_client::over(stream, Encoding::MessagePack, ClientHello::new("test-afar", Role::WindowAfar))
            .expect("connect"),
    )
}

/// The tray's kind of client (TR3).
pub fn connect_watcher(daemon: &Daemon) -> Peer {
    let hello = ClientHello::new("test-watcher", Role::Watcher);
    peer(molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, hello).expect("connect"))
}

pub fn peer<S: Transport>(connected: (Framed<S>, ServerHello)) -> Peer {
    peer_typing(connected, Arc::new(molf_client::Typist::default()))
}

/// A client a person types at, as `typist`: what the window and the phone
/// are, one typist for every connection they make to a host (D361).
pub fn peer_typing<S: Transport>(connected: (Framed<S>, ServerHello), typist: Arc<molf_client::Typist>) -> Peer {
    peer_with(connected, typist, molf_client::Liveness::default())
}

/// `peer_typing`, with its own idea of how soon a silent daemon is gone.
pub fn peer_with<S: Transport>(
    (framed, hello): (Framed<S>, ServerHello),
    typist: Arc<molf_client::Typist>,
    liveness: molf_client::Liveness,
) -> Peer {
    let (tx, rx) = channel();
    let client = Client::start_with(
        framed,
        hello,
        Box::new(move |event| {
            let _ = tx.send(event);
        }),
        typist,
        liveness,
    )
    .expect("client");
    Peer { client, events: rx, seen: Mutex::new(Vec::new()) }
}

impl Peer {
    pub fn call(&self, call: Call) -> CallResult {
        self.client.call_blocking(call, WAIT)
    }

    pub fn ok(&self, call: Call) {
        match self.call(call) {
            CallResult::Ok => {}
            other => panic!("expected ok, got {other:?}"),
        }
    }

    pub fn error(&self, call: Call) -> CallError {
        match self.call(call) {
            CallResult::Error(error) => error,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    /// A recording sent the way the window and the phone send one — in
    /// pieces (`molf_client::upload::recording`) — and what the daemon said
    /// to it, or to the call for its text.
    pub fn transcribe(&self, wav: &[u8]) -> CallResult {
        let sent = futures::executor::block_on(molf_client::upload::recording(
            |call| self.client.request(call),
            wav,
            || false,
        ));
        match sent {
            Ok(audio) => self.call(Call::Transcribe { audio }),
            Err(error) => CallResult::Error(error),
        }
    }

    pub fn transcribe_error(&self, wav: &[u8]) -> CallError {
        match self.transcribe(wav) {
            CallResult::Error(error) => error,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    pub fn spawn(&self, cwd: &Path) -> SessionInfo {
        self.spawn_program(cwd, None, &[])
    }

    pub fn spawn_program(&self, cwd: &Path, program: Option<&str>, args: &[&str]) -> SessionInfo {
        let request = Spawn {
            cwd: WirePath::new(cwd),
            program: program.map(str::to_string),
            args: args.iter().map(|a| a.to_string()).collect(),
            cols: 80,
            rows: 24,
            name: None,
        };
        match self.call(Call::Spawn(request)) {
            CallResult::Spawned { session } => session,
            other => panic!("spawn: {other:?}"),
        }
    }

    pub fn attach(&self, session: SessionId) -> ScreenReplica {
        let mut replica = ScreenReplica::default();
        match self.call(Call::Attach { session, cols: 80, rows: 24, interval_ms: None, observer: false, overscan: 0 }) {
            CallResult::Screen { screen } => {
                replica.apply(&screen).expect("the first screen is a full one");
            }
            other => panic!("attach: {other:?}"),
        }
        replica
    }

    pub fn type_line(&self, session: &SessionInfo, line: &str) {
        self.client.input(session.id, session.incarnation, InputEvent::Text { text: line.to_string() });
        self.client.input(
            session.id,
            session.incarnation,
            InputEvent::Key(KeyInput { key: "enter".into(), mods: 0, text: None, action: KeyAction::Press }),
        );
    }

    /// Whether the daemon ended the connection, within the wait.
    pub fn closed(&self) -> bool {
        self.closed_within(WAIT)
    }

    /// Closed within `wait`: for a close the daemon makes on a clock of its
    /// own, which `WAIT` must not race.
    pub fn closed_within(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            match self.events.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Closed { .. }) => return true,
                Ok(Event::Update(update)) => self.seen.lock().unwrap().push(*update),
                Err(_) => {}
            }
        }
        false
    }

    /// The first update the predicate accepts, within the wait. Everything
    /// else seen on the way is kept for later calls.
    pub fn wait_for<T>(&self, mut pick: impl FnMut(&Update) -> Option<T>) -> Option<T> {
        {
            let mut seen = self.seen.lock().unwrap();
            if let Some(index) = seen.iter().position(|u| pick(u).is_some()) {
                let update = seen.remove(index);
                return pick(&update);
            }
        }
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            match self.events.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Update(update)) => {
                    if let Some(found) = pick(&update) {
                        return Some(found);
                    }
                    self.seen.lock().unwrap().push(*update);
                }
                Ok(Event::Closed { .. }) => return None,
                Err(_) => {}
            }
        }
        None
    }

    /// Folds screen updates into the replica until the text shows up.
    pub fn wait_for_text(&self, session: SessionId, replica: &mut ScreenReplica, needle: &str) -> bool {
        if text_of(replica).contains(needle) {
            return true;
        }
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            let delta = self.wait_for(|u| match u {
                Update::Screen { delta } if delta.session == session => Some(delta.clone()),
                _ => None,
            });
            let Some(delta) = delta else { return false };
            if replica.apply(&delta).is_err() {
                *replica = self.attach(session);
            }
            if text_of(replica).contains(needle) {
                return true;
            }
        }
        false
    }
}

impl Peer {
    /// Folds screen updates into the replica until none has come for a
    /// quarter of a second. A program's last bytes may come a frame after
    /// the text a test waited for: ConPTY paints a word and moves the
    /// cursor in two writes (measured on the Windows stand).
    pub fn settle(&self, session: SessionId, replica: &mut ScreenReplica) {
        let mut quiet_since = Instant::now();
        while quiet_since.elapsed() < Duration::from_millis(250) {
            let delta = match self.events.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Update(update)) => match *update {
                    Update::Screen { delta } if delta.session == session => delta,
                    other => {
                        self.seen.lock().unwrap().push(other);
                        continue;
                    }
                },
                _ => continue,
            };
            if replica.apply(&delta).is_err() {
                *replica = self.attach(session);
            }
            quiet_since = Instant::now();
        }
    }
}

pub fn text_of(replica: &ScreenReplica) -> String {
    replica
        .screen
        .rows
        .iter()
        .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>().trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn folder(temp: &Path, name: &str) -> PathBuf {
    let dir = temp.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    molf_platform::system::canonical(dir).unwrap()
}

/// How many bytes wait unread in a socket's receive buffer.
pub fn buffered(socket: &molf_platform::socket::UnixStream) -> usize {
    #[cfg(unix)]
    {
        let mut buffered: libc::c_int = 0;
        // SAFETY: a plain ioctl on a socket we own, into an int of ours.
        assert_eq!(unsafe { libc::ioctl(std::os::fd::AsRawFd::as_raw_fd(socket), libc::FIONREAD, &mut buffered) }, 0);
        buffered as usize
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Networking::WinSock::{FIONREAD, SOCKET, ioctlsocket};
        let mut buffered: u32 = 0;
        // SAFETY: as above, Winsock's spelling.
        let socket = std::os::windows::io::AsRawSocket::as_raw_socket(socket) as SOCKET;
        assert_eq!(unsafe { ioctlsocket(socket, FIONREAD, &mut buffered) }, 0);
        buffered as usize
    }
}

pub fn until(mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}
