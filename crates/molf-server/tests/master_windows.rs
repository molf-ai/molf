//! The daemon as a master and its worker on Windows (DM15, WIN9a), run as
//! the program a person runs: the worker ended outright, the program in the
//! session lives on in its holder, and the worker the master starts again
//! types into it and resizes its console — which only the holder can.
#![cfg(windows)]

mod common;

use std::{
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

use common::*;
use molf_platform::{Dirs, running, windows::inspect};
use molf_proto::*;

const SERVER: &str = env!("CARGO_BIN_EXE_molf-server");

/// `molf-server stop` on the test's directories, whatever happened.
struct Stop(Vec<String>);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = Command::new(SERVER).arg("stop").args(&self.0).stdout(Stdio::null()).status();
    }
}

/// The worker: the master's child that is `molf-server … worker`.
fn worker(master: u32) -> Option<u32> {
    let all = inspect::snapshot();
    inspect::children(&all, master)
        .into_iter()
        .find(|child| inspect::full_command_line(child.pid).is_some_and(|line| line.contains(" worker")))
        .map(|child| child.pid)
}

/// The programs the holders of `dirs` run: the children of every
/// `molf-hold.exe` whose command line names this test's runtime.
fn held_programs(dirs: &Dirs) -> Vec<(u32, String)> {
    let all = inspect::snapshot();
    let runtime = dirs.holders().to_string_lossy().to_lowercase();
    all.iter()
        .filter(|entry| entry.name.eq_ignore_ascii_case("molf-hold.exe"))
        .filter(|entry| {
            inspect::full_command_line(entry.pid).is_some_and(|line| line.to_lowercase().contains(&runtime))
        })
        .flat_map(|holder| inspect::children(&all, holder.pid))
        .filter(|child| !inspect::is_console_host(&child.name))
        .map(|child| (child.pid, child.name))
        .collect()
}

fn columns(text: &str) -> Option<u16> {
    text.lines().rev().find(|line| line.trim_start().starts_with("Columns:"))?.split(':').nth(1)?.trim().parse().ok()
}

#[test]
fn a_worker_ended_leaves_the_program_and_the_next_one_types_into_it_and_resizes_it() {
    molf_hold::built_for_tests();
    let temp = temp_dir("molf-m");
    let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
    let flags = dirs.as_args();
    let timing = molf_server::Timing { worker_restart: Duration::from_millis(100), ..Default::default() };
    // SAFETY: the one test of this binary, before it starts anything; the
    // daemon started below inherits it.
    unsafe { std::env::set_var(molf_server::timing::ENV, timing.to_env()) };
    let mut args = vec!["daemon".to_string()];
    args.extend(flags.iter().cloned());
    molf_platform::process::spawn_detached(Path::new(SERVER), &args).expect("the daemon started");
    let _stop = Stop(flags);
    let mut master = None;
    assert!(until(|| {
        master = match running::daemon(&dirs) {
            running::Daemon::Running { pid, exe, .. } => {
                assert!(exe.is_some(), "the record names no program");
                Some(pid)
            }
            _ => None,
        };
        master.is_some() && dirs.socket().exists()
    }));
    let master = master.unwrap();
    let connect = || {
        let mut connected = None;
        assert!(until(|| {
            connected = molf_client::connect(&dirs.socket(), Encoding::MessagePack, ClientHello::window("test")).ok();
            connected.is_some()
        }));
        peer(connected.unwrap())
    };

    let window = connect();
    let session = window.spawn_program(&tmp(), Some("cmd.exe"), &["/d", "/q", "/k", "prompt $G"]);
    let mut screen = window.attach(session.id);
    assert!(window.wait_for_text(session.id, &mut screen, ">"), "{}", text_of(&screen));
    let mut programs = Vec::new();
    assert!(until(|| {
        programs = held_programs(&dirs);
        !programs.is_empty()
    }));
    let (program, name) = programs[0].clone();
    // A child of its holder, not of the daemon.
    assert!(name.eq_ignore_ascii_case("cmd.exe"), "{programs:?}");

    let first = worker(master).expect("a worker");
    molf_platform::process::kill(first).unwrap();
    let mut second = None;
    assert!(until(|| {
        second = worker(master).filter(|pid| *pid != first);
        second.is_some()
    }));
    assert!(molf_platform::process::alive(program), "the program outlives the worker");

    let window = connect();
    let after = match window.call(Call::ListSessions) {
        CallResult::Sessions { sessions } => sessions,
        other => panic!("{other:?}"),
    };
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [session.id], "the same session");
    let after = after.into_iter().next().unwrap();
    let mut screen = window.attach(after.id);
    window.type_line(&after, "echo typed-after-the-crash");
    assert!(window.wait_for_text(after.id, &mut screen, "typed-after-the-crash"), "{}", text_of(&screen));

    window.ok(Call::Resize { session: after.id, cols: 100, rows: 30, overscan: 0, cell: None });
    window.type_line(&after, "mode con");
    assert!(
        until(|| {
            window.settle(after.id, &mut screen);
            columns(&text_of(&screen)) == Some(100)
        }),
        "the console was not resized:\n{}",
        text_of(&screen)
    );
    assert_eq!(held_programs(&dirs).first().map(|p| p.0), Some(program), "the same program");
    window.ok(Call::Kill { session: after.id, incarnation: after.incarnation, if_idle: false });
}

/// The daemon of `dirs` started as a window starts it, with `timing`; the
/// master's pid once its socket is there. The timing travels in the
/// environment, set under a lock: each test sets its own before its spawn.
fn start_master(dirs: &Dirs, timing: molf_server::Timing) -> u32 {
    static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let mut args = vec!["daemon".to_string()];
    args.extend(dirs.as_args());
    {
        let _one = SPAWN.lock().unwrap();
        // SAFETY: on Windows the environment block is the system's, guarded
        // by it; the lock keeps one test's value until its spawn has read it.
        unsafe { std::env::set_var(molf_server::timing::ENV, timing.to_env()) };
        molf_platform::process::spawn_detached(Path::new(SERVER), &args).expect("the daemon started");
    }
    let mut master = None;
    assert!(until(|| {
        master = match running::daemon(dirs) {
            running::Daemon::Running { pid, .. } => Some(pid),
            _ => None,
        };
        master.is_some() && dirs.socket().exists()
    }));
    master.unwrap()
}

fn sessions_of(dirs: &Dirs) -> Vec<SessionId> {
    let mut connected = None;
    assert!(until(|| {
        connected = molf_client::connect(&dirs.socket(), Encoding::MessagePack, ClientHello::window("test")).ok();
        connected.is_some()
    }));
    match peer(connected.unwrap()).call(Call::ListSessions) {
        CallResult::Sessions { sessions } => sessions.into_iter().map(|s| s.id).collect(),
        other => panic!("{other:?}"),
    }
}

/// A daemon other than `not` holding the lock of `dirs`, with its socket.
fn next_daemon(dirs: &Dirs, not: &[u32]) -> Option<u32> {
    let mut next = None;
    let found = until(|| {
        next = match running::daemon(dirs) {
            running::Daemon::Running { pid, .. } if !not.contains(&pid) => Some(pid),
            _ => None,
        };
        next.is_some() && dirs.socket().exists()
    });
    found.then(|| next.unwrap())
}

/// DM15 on Windows: the master ended on its own, its worker hears its stdin
/// close, leaves the sessions to a daemon it starts through `spawn_daemon`,
/// and the same session, the same program, comes back under a new master.
#[test]
fn a_worker_without_its_master_hands_the_sessions_over() {
    molf_hold::built_for_tests();
    let temp = temp_dir("molf-m");
    let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
    let _stop = Stop(dirs.as_args());
    let timing = molf_server::Timing { worker_restart: Duration::from_millis(100), ..Default::default() };
    let master = start_master(&dirs, timing);
    let worker = worker(master).expect("a worker");
    let session = {
        let mut connected = None;
        assert!(until(|| {
            connected = molf_client::connect(&dirs.socket(), Encoding::MessagePack, ClientHello::window("test")).ok();
            connected.is_some()
        }));
        peer(connected.unwrap()).spawn_program(&tmp(), Some("cmd.exe"), &["/d", "/q", "/k", "prompt $G"]).id
    };
    let mut programs = Vec::new();
    assert!(until(|| {
        programs = held_programs(&dirs);
        !programs.is_empty()
    }));
    molf_platform::process::kill(master).unwrap();
    assert!(until(|| !molf_platform::process::alive(worker)), "the worker stayed without its master");
    let next = next_daemon(&dirs, &[master, worker]).unwrap_or_else(|| {
        panic!("no new daemon:\n{}", std::fs::read_to_string(dirs.daemon_log()).unwrap_or_default())
    });
    assert_eq!(sessions_of(&dirs), [session]);
    assert!(self::worker(next).is_some(), "a worker under the new master");
    assert_eq!(held_programs(&dirs).first().map(|p| p.0), Some(programs[0].0), "the same program");
}

/// D312 on Windows: a worker whose build is not its master's starts a daemon
/// of its own build through `spawn_daemon`, serving nothing itself, and that
/// daemon takes the sessions over.
#[test]
fn a_worker_of_another_build_hands_over() {
    molf_hold::built_for_tests();
    let temp = temp_dir("molf-m");
    let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
    let flags = dirs.as_args();
    let _stop = Stop(flags.clone());
    // A pause long enough that the master, its worker gone, starts none
    // before it is ended too: the sessions are left to their holders alone.
    let timing = molf_server::Timing { worker_restart: Duration::from_secs(60), ..Default::default() };
    let master = start_master(&dirs, timing);
    let session = {
        let mut connected = None;
        assert!(until(|| {
            connected = molf_client::connect(&dirs.socket(), Encoding::MessagePack, ClientHello::window("test")).ok();
            connected.is_some()
        }));
        peer(connected.unwrap()).spawn_program(&tmp(), Some("cmd.exe"), &["/d", "/q", "/k", "prompt $G"]).id
    };
    let mut programs = Vec::new();
    assert!(until(|| {
        programs = held_programs(&dirs);
        !programs.is_empty()
    }));
    let first = worker(master).expect("a worker");
    molf_platform::process::kill(first).unwrap();
    assert!(until(|| !molf_platform::process::alive(first)));
    molf_platform::process::kill(master).unwrap();
    assert!(until(|| !running::lock_held(&dirs).unwrap()), "the lock outlived the master");
    let mut lone = Command::new(SERVER)
        .args(["worker", "--build", "another"])
        .args(&flags)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let status = lone.wait().unwrap();
    assert!(status.success(), "{status:?}");
    next_daemon(&dirs, &[master, first]).unwrap_or_else(|| {
        panic!("no new daemon:\n{}", std::fs::read_to_string(dirs.daemon_log()).unwrap_or_default())
    });
    assert_eq!(sessions_of(&dirs), [session]);
    assert_eq!(held_programs(&dirs).first().map(|p| p.0), Some(programs[0].0), "the same program");
}
