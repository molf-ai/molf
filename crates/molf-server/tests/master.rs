//! The daemon as a master and its worker (D308, D312), run as the program a
//! person runs: a worker that dies is started again with the sessions in
//! place; one that leaves on purpose takes the master along; one without
//! its master, or of another build, hands the sessions to a new daemon.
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
    start_paced(home, Duration::from_millis(100))
}

/// As `start`, the first pause after a crash `pause` long.
fn start_paced(home: &Home, pause: Duration) -> u32 {
    start_timed(home, molf_server::Timing { worker_restart: pause, ..Default::default() })
}

/// As `start`, with the master's waits as `timing` says.
fn start_timed(home: &Home, timing: molf_server::Timing) -> u32 {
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
            cwd: WirePath::new(PathBuf::from("/tmp")),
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

/// `SIGTERM` to the worker alone — what systemd sends every process of
/// the session's cgroup at a logout, the holders living on under linger:
/// the worker writes what is marked, dies of the signal as before, and
/// the master starts another, which takes the sessions over (DM12c).
#[test]
fn a_worker_ended_by_sigterm_is_replaced_and_the_sessions_stay() {
    let home = home();
    let master = start(&home);
    let first = worker(master).expect("a worker");
    let window = connect(&home);
    let session = window.spawn("exec sleep 60").id;
    signal(first, libc::SIGTERM);
    assert!(until(|| worker(master).is_some_and(|pid| pid != first)));
    assert_eq!(connect(&home).sessions(), [session]);
    let log = std::fs::read_to_string(home.dirs.daemon_log()).unwrap_or_default();
    assert!(log.contains("SIGTERM: the sessions' last output is written first"), "{log}");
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
/// session. The restart starts the next daemon itself and returns once it
/// serves, of this build as its record says (D313).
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
    let build = String::from_utf8(Command::new(SERVER).arg("version").output().unwrap().stdout).unwrap();
    match running::daemon(&home.dirs) {
        running::Daemon::Running { pid, build: now, .. } => {
            assert_ne!(pid, master);
            assert_eq!(now, build.trim());
        }
        other => panic!("no daemon after the restart: {other:?}"),
    }
    assert_eq!(connect(&home).sessions(), [session]);
}

/// A stop that comes while no worker runs — in the pause before a crashed
/// one comes back — does not wait out the pause: a worker starts with the
/// stop in its input, hangs every holder up, and the master leaves with it.
/// Nothing is left for a next daemon to finish.
#[test]
fn a_stop_in_the_pause_before_a_worker_ends_the_sessions() {
    let home = home();
    let master = start_paced(&home, Duration::from_secs(30));
    let program = home._temp.path().join("program");
    connect(&home).spawn(&format!("echo $$ > {}; exec sleep 60", program.display()));
    let program = read_pid(&program);
    let first = worker(master).expect("a worker");
    signal(first, libc::SIGKILL);
    assert!(until(|| worker(master).is_none()));
    signal(master, libc::SIGTERM);
    assert!(until(|| !alive(master)), "the master waited out its pause");
    assert!(until(|| !alive(program)), "the program outlived the stop");
    assert!(until(|| held(&home) == 0));
    assert!(!running::lock_held(&home.dirs).unwrap());
    assert!(!home.dirs.stopping().exists());
}

/// The master's waits for a worker that will not carry its wish out:
/// crashes restarted at once, a second for the wish.
fn start_impatient(home: &Home) -> u32 {
    start_timed(
        home,
        molf_server::Timing {
            worker_restart: Duration::from_millis(100),
            worker_deadline: Duration::from_secs(1),
            ..Default::default()
        },
    )
}

/// A worker that hangs — stopped here, so that it reads nothing and does
/// nothing — and is asked to stop: past its deadline the master ends it,
/// and the next worker, started with the stop, hangs the holders up (D318).
#[test]
fn a_worker_that_hangs_on_a_stop_is_ended_and_the_stop_goes_through() {
    let home = home();
    let master = start_impatient(&home);
    let program = home._temp.path().join("program");
    connect(&home).spawn(&format!("echo $$ > {}; exec sleep 60", program.display()));
    let program = read_pid(&program);
    let first = worker(master).expect("a worker");
    signal(first, libc::SIGSTOP);
    let asked = Instant::now();
    signal(master, libc::SIGTERM);
    assert!(until(|| !alive(first)), "the hung worker was left");
    assert!(asked.elapsed() >= Duration::from_secs(1), "ended before its deadline: {:?}", asked.elapsed());
    assert!(until(|| !alive(master)), "the master did not leave");
    assert!(until(|| !alive(program)), "the program outlived the stop");
    assert!(until(|| held(&home) == 0));
    assert!(!running::lock_held(&home.dirs).unwrap());
    let log = std::fs::read_to_string(home.dirs.daemon_log()).unwrap_or_default();
    assert!(log.contains("did not carry the wish out in time"), "{log}");
}

/// `molf-server stop` is asked of the master whatever its worker does
/// (D319): with the worker hung, the stop goes through within the
/// command's own wait, and the command says it stopped.
#[test]
fn molf_server_stop_goes_through_a_hung_worker() {
    let home = home();
    let master = start_impatient(&home);
    let program = home._temp.path().join("program");
    connect(&home).spawn(&format!("echo $$ > {}; exec sleep 60", program.display()));
    let program = read_pid(&program);
    let first = worker(master).expect("a worker");
    signal(first, libc::SIGSTOP);
    let out = Command::new(SERVER).arg("stop").args(&home.flags).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!running::lock_held(&home.dirs).unwrap(), "the command returned before the master left");
    assert!(until(|| !alive(master)));
    assert!(until(|| !alive(program)), "the program outlived the stop");
    assert!(until(|| held(&home) == 0));
}

/// The same hang on a restart: the master ends the worker and leaves, the
/// restart starts the next daemon, and the session is still there.
#[test]
fn a_worker_that_hangs_on_a_restart_is_ended_and_the_sessions_stay() {
    let home = home();
    let master = start_impatient(&home);
    let window = connect(&home);
    let session = window.spawn("exec sleep 60").id;
    drop(window);
    let first = worker(master).expect("a worker");
    signal(first, libc::SIGSTOP);
    let out = Command::new(SERVER).arg("restart").args(&home.flags).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("Restarted"), "{out:?}");
    assert!(!alive(first) && !alive(master));
    assert_eq!(connect(&home).sessions(), [session]);
    let log = std::fs::read_to_string(home.dirs.daemon_log()).unwrap_or_default();
    assert!(log.contains("did not carry the wish out in time"), "{log}");
}

/// In the pause the daemon is starting, and `status` says so, counting the
/// holders by their names.
#[test]
fn status_in_the_pause_says_starting() {
    let home = home();
    let master = start_paced(&home, Duration::from_secs(30));
    connect(&home).spawn("exec sleep 60");
    signal(worker(master).expect("a worker"), libc::SIGKILL);
    assert!(until(|| worker(master).is_none()));
    let out = Command::new(SERVER).arg("status").args(&home.flags).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(said.contains("starting") && said.contains("1 session"), "{said}");
}

/// The master killed on its own: the worker leaves the sessions to a new
/// daemon it starts, as a restart does, and the same sessions come back
/// under a new master.
#[test]
fn a_worker_without_its_master_hands_the_sessions_over() {
    let home = home();
    let master = start(&home);
    let worker = worker(master).expect("a worker");
    let session = connect(&home).spawn("exec sleep 60").id;
    signal(master, libc::SIGKILL);
    assert!(until(|| !alive(worker)), "the worker stayed without its master");
    let mut next = None;
    assert!(
        until(|| {
            next = match running::daemon(&home.dirs) {
                running::Daemon::Running { pid, .. } if pid != master && pid != worker => Some(pid),
                _ => None,
            };
            next.is_some() && home.dirs.socket().exists()
        }),
        "no new daemon:\n{}",
        std::fs::read_to_string(home.dirs.daemon_log()).unwrap_or_default()
    );
    assert_eq!(connect(&home).sessions(), [session]);
    assert!(self::worker(next.unwrap()).is_some(), "a worker under the new master");
}

/// A worker whose build is not its master's — the file replaced under a
/// running master — serves nothing: it starts a daemon of its own build,
/// which takes the sessions over.
#[test]
fn a_worker_of_another_build_hands_over() {
    let home = home();
    let master = start(&home);
    let session = connect(&home).spawn("exec sleep 60").id;
    // The daemon gone as in a crash: master first, so that nothing hands
    // over, then the worker.
    let first = worker(master).expect("a worker");
    signal(first, libc::SIGSTOP);
    signal(master, libc::SIGKILL);
    signal(first, libc::SIGKILL);
    assert!(until(|| !alive(first) && !running::lock_held(&home.dirs).unwrap()));
    let mut lone = Command::new(SERVER)
        .args(["worker", "--build", "another"])
        .args(&home.flags)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let status = lone.wait().unwrap();
    assert!(status.success(), "{status:?}");
    assert!(until(
        || matches!(running::daemon(&home.dirs), running::Daemon::Running { .. }) && home.dirs.socket().exists()
    ));
    assert_eq!(connect(&home).sessions(), [session]);
}

/// A restart the worker is told before it has read anything is carried out
/// once it is up: it serves nobody, keeps the sessions in their holders,
/// and leaves — without starting a daemon, which is the restarter's.
#[test]
fn a_restart_told_before_the_worker_reads_is_carried_out() {
    use std::io::Write as _;
    let home = home();
    let master = start(&home);
    let program = home._temp.path().join("program");
    connect(&home).spawn(&format!("echo $$ > {}; exec sleep 60", program.display()));
    let program = read_pid(&program);
    let first = worker(master).expect("a worker");
    signal(first, libc::SIGSTOP);
    signal(master, libc::SIGKILL);
    signal(first, libc::SIGKILL);
    assert!(until(|| !alive(first) && !running::lock_held(&home.dirs).unwrap()));
    let build = Command::new(SERVER).arg("version").output().unwrap().stdout;
    let build = String::from_utf8_lossy(&build).trim().to_string();
    let mut lone = Command::new(SERVER)
        .args(["worker", "--build", &build])
        .args(&home.flags)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = lone.stdin.take().unwrap();
    input.write_all(b"R").unwrap();
    let status = lone.wait().unwrap();
    assert!(status.success(), "{status:?}");
    drop(input);
    assert!(alive(program), "the session ended");
    assert_eq!(held(&home), 1);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!running::lock_held(&home.dirs).unwrap(), "a daemon was started");
}

/// A worker that cannot run here at all — its socket's path too long to
/// bind — says so with its exit code, and the master leaves instead of
/// starting it again once a minute.
#[test]
fn a_worker_that_cannot_run_here_takes_the_master_along() {
    let temp = tempfile::Builder::new().prefix("molf-m").tempdir_in("/tmp").unwrap();
    let long = temp.path().join("r".repeat(110));
    let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), long);
    let status = Command::new(SERVER).arg("daemon").args(dirs.as_args()).status().unwrap();
    assert!(status.success());
    let log = || std::fs::read_to_string(dirs.daemon_log()).unwrap_or_default();
    assert!(until(|| log().contains("cannot run here") && log().contains("leaving")), "{}", log());
    assert!(until(|| !running::lock_held(&dirs).unwrap()), "the master kept the lock");
    assert!(!log().contains("worker died"), "{}", log());
}

/// `molf-server stop` with no daemon at all and sessions in their holders:
/// a daemon is started to stop them, and they end.
#[test]
fn stop_without_a_daemon_ends_the_holders() {
    let home = home();
    let master = start(&home);
    let program = home._temp.path().join("program");
    connect(&home).spawn(&format!("echo $$ > {}; exec sleep 60", program.display()));
    let program = read_pid(&program);
    let first = worker(master).expect("a worker");
    signal(first, libc::SIGSTOP);
    signal(master, libc::SIGKILL);
    signal(first, libc::SIGKILL);
    assert!(until(|| !alive(first) && !running::lock_held(&home.dirs).unwrap()));
    assert!(alive(program));
    let out = Command::new(SERVER).arg("stop").args(&home.flags).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(until(|| !alive(program)), "the program outlived the stop");
    assert!(until(|| held(&home) == 0));
    assert!(until(|| !running::lock_held(&home.dirs).unwrap()));
}

fn read_pid(path: &std::path::Path) -> u32 {
    let mut pid = None;
    assert!(until(|| {
        pid = std::fs::read_to_string(path).ok().and_then(|text| text.trim().parse().ok());
        pid.is_some()
    }));
    pid.unwrap()
}

/// The holders' names in the test's `runtime/h`.
fn held(home: &Home) -> usize {
    std::fs::read_dir(home.dirs.holders()).map(|dir| dir.count()).unwrap_or(0)
}
