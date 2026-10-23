//! A daemon's environment is the login shell's, not its starter's (D208):
//! what a terminal leaves behind never reaches a session, what the profile
//! sets does, and a profile that hangs costs ten seconds, not the daemon.

// The login shell is Unix's (D208). On Windows the environment comes from the
// registry instead (D266): molf-session's `a_variable_set_in_the_registry_…`.
#![cfg(unix)]

use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use molf_proto::{Call, CallResult, Encoding, Spawn, WirePath};

const SERVER: &str = env!("CARGO_BIN_EXE_molf-server");

struct Home {
    temp: tempfile::TempDir,
    flags: Vec<String>,
}

/// Under `/tmp` whatever `TMPDIR` says: a socket path is capped near 108
/// bytes. `profile` is the person's `~/.profile`.
fn home(profile: &str) -> Home {
    let temp = tempfile::Builder::new().prefix("molf-l").tempdir_in("/tmp").unwrap();
    std::fs::write(temp.path().join(".profile"), profile).unwrap();
    let flags = ["c", "s", "r"]
        .iter()
        .zip(["--config-dir", "--state-dir", "--runtime-dir"])
        .flat_map(|(dir, flag)| [flag.to_string(), temp.path().join(dir).display().to_string()])
        .collect();
    Home { temp, flags }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = Command::new(SERVER).arg("stop").args(&self.flags).stdout(Stdio::null()).status();
    }
}

/// The daemon started the way a terminal starts it, with a terminal's
/// leftovers; `sh` is the person's shell, so its profile is `~/.profile`.
fn start(home: &Home) {
    start_timed(home, molf_server::Timing::default());
}

fn start_timed(home: &Home, timing: molf_server::Timing) {
    let status = Command::new(SERVER)
        .arg("daemon")
        .env(molf_server::timing::ENV, timing.to_env())
        .args(&home.flags)
        .env("HOME", home.temp.path())
        .env("SHELL", "/bin/sh")
        .env("VSCODE_IPC_HOOK_CLI", "/nonexistent/vscode.sock")
        .env("KITTY_WINDOW_ID", "7")
        // A session bus with nobody on it: the person's own systemd would
        // tell this daemon's sessions of the person's desktop (D322).
        .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", home.temp.path().join("no-bus").display()))
        .status()
        .unwrap();
    assert!(status.success());
}

/// The environment of a new session, as `env` writes it down.
fn session_env(home: &Home) -> String {
    let socket = PathBuf::from(&home.flags[5]).join("daemon.sock");
    let deadline = Instant::now() + Duration::from_secs(30);
    let (framed, hello) = loop {
        match molf_client::connect(&socket, Encoding::MessagePack, molf_proto::ClientHello::window("test")) {
            Ok(connected) => break connected,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => panic!("no daemon: {error}"),
        }
    };
    let client = molf_client::Client::start(framed, hello, Box::new(|_| {})).unwrap();
    let out = home.temp.path().join("env.txt");
    let spawn = Spawn {
        cwd: WirePath::new(home.temp.path()),
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), format!("env > '{}'; sleep 30", out.display())],
        cols: 80,
        rows: 24,
        name: None,
    };
    assert!(matches!(client.call_blocking(Call::Spawn(spawn), Duration::from_secs(10)), CallResult::Spawned { .. }));
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::metadata(&out).map_or(true, |m| m.len() == 0) {
        assert!(Instant::now() < deadline, "the session wrote nothing");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(100));
    client.close(Duration::from_millis(300));
    std::fs::read_to_string(out).unwrap()
}

fn has(env: &str, name: &str) -> bool {
    env.lines().any(|line| line.starts_with(&format!("{name}=")))
}

#[test]
fn a_session_has_the_profiles_environment_and_not_the_terminals() {
    let home = home("export FROM_THE_PROFILE=yes\n");
    start(&home);
    let env = session_env(&home);
    assert!(env.contains("FROM_THE_PROFILE=yes\n"), "{env}");
    assert!(!has(&env, "VSCODE_IPC_HOOK_CLI") && !has(&env, "KITTY_WINDOW_ID"), "{env}");
    assert!(has(&env, "PATH") && has(&env, "HOME"));
}

/// Interactive, the profile waits for ever; the daemon gives up on it after
/// its wait — ten seconds for a person, two here — asks again without `-i`,
/// and serves.
#[test]
fn a_profile_that_hangs_does_not_hold_the_daemon() {
    let home = home("case $- in *i*) sleep 60 ;; esac\nexport FROM_THE_PROFILE=second\n");
    let wait = Duration::from_secs(2);
    let started = Instant::now();
    start_timed(&home, molf_server::Timing { login_shell: wait, ..Default::default() });
    let env = session_env(&home);
    assert!(env.contains("FROM_THE_PROFILE=second\n"), "{env}");
    assert!(started.elapsed() >= wait, "the interactive shell was not waited for: {:?}", started.elapsed());
    assert!(started.elapsed() < wait * 5, "took {:?}", started.elapsed());
}
