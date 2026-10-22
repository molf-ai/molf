//! The daemon as a master and its worker (holders.md, step 2a, D308), run as
//! the program a person runs: a worker that dies is started again with the
//! sessions in place; one that leaves on purpose takes the master along.
#![cfg(unix)]

use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use molf_platform::{Dirs, running};
use molf_proto::{Call, CallResult, ClientHello, Encoding, Spawn, WirePath};

const SERVER: &str = env!("CARGO_BIN_EXE_molf-server");
const WAIT: Duration = Duration::from_secs(20);

struct Home {
    _temp: tempfile::TempDir,
    dirs: Dirs,
    flags: Vec<String>,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = Command::new(SERVER).arg("stop").args(&self.flags).stdout(Stdio::null()).status();
    }
}

fn home() -> Home {
    molf_hold::built_for_tests();
    let temp = tempfile::Builder::new().prefix("molf-m").tempdir_in("/tmp").unwrap();
    let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
    let flags = dirs.as_args();
    Home { _temp: temp, dirs, flags }
}

/// The master, started as a window starts it, with crashes restarted after
/// a tenth of a second instead of a second.
fn start(home: &Home) -> u32 {
    let timing = molf_server::Timing { worker_restart: Duration::from_millis(100), ..Default::default() };
    let status = Command::new(SERVER)
        .arg("daemon")
        .args(&home.flags)
        // The aborted worker's core, if the system keeps one, lands there.
        .current_dir(home._temp.path())
        .env(molf_server::timing::ENV, timing.to_env())
        .status()
        .unwrap();
    assert!(status.success());
    let mut master = None;
    assert!(until(|| {
        master = match running::daemon(&home.dirs) {
            running::Daemon::Running { pid, .. } => Some(pid),
            _ => None,
        };
        master.is_some() && home.dirs.socket().exists()
    }));
    master.unwrap()
}

fn until(mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// The children of `pid`, from `ps`, which both systems have.
fn children(pid: u32) -> Vec<u32> {
    let out = Command::new("ps").args(["-A", "-o", "pid=,ppid="]).output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let child: u32 = fields.next()?.parse().ok()?;
            let parent: u32 = fields.next()?.parse().ok()?;
            (parent == pid).then_some(child)
        })
        .collect()
}

/// The worker: the master's child that is `molf-server`, not the tray.
fn worker(master: u32) -> Option<u32> {
    children(master).into_iter().find(|child| {
        let out = Command::new("ps").args(["-p", &child.to_string(), "-o", "args="]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains("worker")
    })
}

fn alive(pid: u32) -> bool {
    molf_platform::process::alive(pid)
}

fn signal(pid: u32, signal: libc::c_int) {
    assert_eq!(unsafe { libc::kill(pid as libc::pid_t, signal) }, 0);
}

struct Window {
    client: std::sync::Arc<molf_client::Client>,
}

fn connect(home: &Home) -> Window {
    let mut connected = None;
    assert!(until(|| {
        connected = molf_client::connect(&home.dirs.socket(), Encoding::MessagePack, ClientHello::window("test")).ok();
        connected.is_some()
    }));
    let (framed, hello) = connected.unwrap();
    Window { client: molf_client::Client::start(framed, hello, Box::new(|_| {})).unwrap() }
}

impl Window {
    fn spawn(&self, script: &str) -> molf_proto::SessionInfo {
        let request = Spawn {
            cwd: WirePath::new(&PathBuf::from("/tmp")),
            program: Some("/bin/sh".into()),
            args: vec!["-c".into(), script.into()],
            cols: 80,
            rows: 24,
            name: None,
        };
        match self.client.call_blocking(Call::Spawn(request), WAIT) {
            CallResult::Spawned { session } => session,
            other => panic!("{other:?}"),
        }
    }

    fn sessions(&self) -> Vec<molf_proto::SessionId> {
        match self.client.call_blocking(Call::ListSessions, WAIT) {
            CallResult::Sessions { sessions } => sessions.into_iter().map(|s| s.id).collect(),
            other => panic!("{other:?}"),
        }
    }
}

/// `kill -9` of the worker, or its abort on a panic: another worker comes,
/// and the session is still there.
#[test]
fn a_worker_that_dies_is_replaced_and_the_sessions_stay() {
    let home = home();
    let master = start(&home);
    let first = worker(master).expect("a worker");
    let window = connect(&home);
    let session = window.spawn("exec sleep 60").id;

    signal(first, libc::SIGKILL);
    let mut second = None;
    assert!(until(|| {
        second = worker(master).filter(|pid| *pid != first);
        second.is_some()
    }));
    assert_eq!(connect(&home).sessions(), [session]);

    // A panic is an abort: not code 0, so not a worker that left on purpose.
    signal(second.unwrap(), libc::SIGABRT);
    assert!(until(|| worker(master).is_some_and(|pid| pid != second.unwrap())));
    assert_eq!(connect(&home).sessions(), [session]);
    assert!(alive(master));
}

/// Crash after crash, the master waits longer each time: a tenth of a
/// second, then a second (ten times the first).
#[test]
fn the_pauses_grow_with_each_crash() {
    let home = home();
    let master = start(&home);
    let mut pauses = Vec::new();
    for _ in 0..2 {
        let pid = worker(master).expect("a worker");
        let killed = Instant::now();
        signal(pid, libc::SIGKILL);
        assert!(until(|| worker(master).is_some_and(|now| now != pid)));
        pauses.push(killed.elapsed());
    }
    assert!(pauses[0] < Duration::from_millis(900), "{pauses:?}");
    assert!(pauses[1] >= Duration::from_secs(1), "{pauses:?}");
}

/// SIGTERM to the master is an orderly stop: the sessions close, both
/// processes leave, the lock is free.
#[test]
fn sigterm_to_the_master_ends_everything() {
    let home = home();
    let master = start(&home);
    let worker = worker(master).expect("a worker");
    connect(&home).spawn("exec sleep 60");
    signal(master, libc::SIGTERM);
    assert!(until(|| !alive(master) && !alive(worker)));
    assert!(!running::lock_held(&home.dirs).unwrap());
    assert!(until(|| std::fs::read_dir(home.dirs.holders()).map(|d| d.count()).unwrap_or(0) == 0));
}

/// The worker leaving on its own — idle, with nothing to keep (DM3) — takes
/// the master along.
#[test]
fn a_worker_that_leaves_on_purpose_takes_the_master_along() {
    let home = home();
    std::fs::create_dir_all(&home.dirs.config).unwrap();
    std::fs::write(home.dirs.daemon_file(), r#"{ "idle_exit_seconds": 1 }"#).unwrap();
    // Not `start`: a second of idleness may end it before it is looked at.
    let status = Command::new(SERVER).arg("daemon").args(&home.flags).current_dir(home._temp.path()).status().unwrap();
    assert!(status.success());
    let log = || std::fs::read_to_string(home.dirs.daemon_log()).unwrap_or_default();
    assert!(until(|| log().contains("worker started") && log().matches("leaving").count() >= 2), "{}", log());
    assert!(until(|| !running::lock_held(&home.dirs).unwrap()), "the master kept the lock");
    assert!(!log().contains("worker died"), "{}", log());
}

/// `molf-server restart`: a new master and worker, the same program in the
/// session.
#[test]
fn restart_keeps_the_sessions() {
    let home = home();
    let master = start(&home);
    let window = connect(&home);
    let session = window.spawn("exec sleep 60").id;
    drop(window);
    let out = Command::new(SERVER).arg("restart").args(&home.flags).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("Restarted"), "{out:?}");
    assert!(!alive(master));
    let next = start(&home);
    assert_ne!(next, master);
    assert_eq!(connect(&home).sessions(), [session]);
}

/// A stop that comes while no worker runs — in the pause before a crashed
/// one comes back — is still a stop: the next daemon has no sessions, and
/// no holder lives on.
#[test]
fn a_stop_in_the_pause_before_a_worker_ends_the_sessions() {
    let home = home();
    let master = start(&home);
    connect(&home).spawn("exec sleep 60");
    // The second crash in a row: a second's pause, long enough to stop in.
    let first = worker(master).expect("a worker");
    signal(first, libc::SIGKILL);
    assert!(until(|| worker(master).is_some_and(|pid| pid != first)));
    signal(worker(master).unwrap(), libc::SIGKILL);
    assert!(until(|| worker(master).is_none()));
    signal(master, libc::SIGTERM);
    assert!(until(|| !alive(master)));

    start(&home);
    assert_eq!(connect(&home).sessions(), []);
    assert!(until(|| std::fs::read_dir(home.dirs.holders()).map(|d| d.count()).unwrap_or(0) == 0));
}

/// The master killed on its own: the worker takes the lock and serves on,
/// so no second daemon starts beside it.
#[test]
fn a_worker_without_its_master_holds_the_lock() {
    let home = home();
    let master = start(&home);
    let worker = worker(master).expect("a worker");
    let session = connect(&home).spawn("exec sleep 60").id;
    signal(master, libc::SIGKILL);
    assert!(until(|| matches!(running::daemon(&home.dirs), running::Daemon::Running { pid, .. } if pid == worker)));
    assert_eq!(connect(&home).sessions(), [session]);
}
