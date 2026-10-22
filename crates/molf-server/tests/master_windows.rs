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
            running::Daemon::Running { pid, holders, .. } => {
                assert!(holders.is_some(), "the record names no holders");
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

    window.ok(Call::Resize { session: after.id, cols: 100, rows: 30, overscan: 0 });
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
