//! Terminals after a reboot, a logout and Shut down daemon (spec/daemon.md
//! DM12–DM12e, D327–D336): the daemon writes its sessions down, and the
//! next `molf` brings them back — the same ids, so the same tabs, each in
//! its folder with a fresh shell. A reboot is played the way systemd ends a
//! user's cgroup: `SIGTERM` to every process of molf and every program in
//! its sessions at once, the window among them; a power cut as `kill -9`.
//!
//! Output history needs a keyring on the test's bus; these tests run with
//! `sessions.keep_output: false` (the harness's default), and the history
//! itself is the daemon's tests' (`molf-server/tests/restore.rs`).

use std::{collections::BTreeSet, path::Path, time::Duration};

use live::{SOON, STARTUP, app::App, holds, procs, wait_until};
use molf_proto::{Call, CallResult, SessionInfo};

/// Every process of this test's molf and everything its holders started.
fn everything(app: &App) -> Vec<u32> {
    let mut pids: Vec<u32> = app.daemons();
    pids.extend(app.workers());
    pids.extend(app.windows_processes());
    let holders = app.holders();
    pids.extend(&holders);
    pids.extend(descendants(&holders));
    pids
}

/// The processes under `roots`, at any depth.
fn descendants(roots: &[u32]) -> Vec<u32> {
    let table: Vec<(u32, u32)> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            Some((pid, procs::parent_of(pid)?))
        })
        .collect();
    let mut found: Vec<u32> = Vec::new();
    let mut frontier: Vec<u32> = roots.to_vec();
    while let Some(parent) = frontier.pop() {
        for (pid, _) in table.iter().filter(|(_, of)| *of == parent) {
            if !found.contains(pid) {
                found.push(*pid);
                frontier.push(*pid);
            }
        }
    }
    found
}

fn signal_all(pids: &[u32], signal: i32) {
    for pid in pids {
        // SAFETY: a plain syscall on pids of this test's processes.
        unsafe { libc::kill(*pid as i32, signal) };
    }
}

/// The ids on disk, as the daemon names its folders.
fn on_disk(app: &App) -> BTreeSet<u64> {
    std::fs::read_dir(app.dirs.state.join("sessions"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| u64::from_str_radix(entry.file_name().to_str()?, 16).ok())
        .collect()
}

/// Waits until every session's record on disk names the folder the daemon
/// knows it in: a change is written at most five seconds later (DM12a),
/// and a power cut keeps only what was written.
fn written(app: &App, sessions: &[SessionInfo]) {
    wait_until("the folders written down", Duration::from_secs(15), || {
        sessions
            .iter()
            .all(|session| {
                let record = app.dirs.state.join("sessions").join(format!("{:x}", session.id.0)).join("record.json");
                std::fs::read(record)
                    .ok()
                    .and_then(|text| serde_json::from_slice::<serde_json::Value>(&text).ok())
                    .is_some_and(|record| record["cwd"].as_str() == session.cwd.0.to_str())
            })
            .then_some(())
    });
}

fn ids(sessions: &[SessionInfo]) -> BTreeSet<u64> {
    sessions.iter().map(|session| session.id.0).collect()
}

/// Two tabs, the second in a folder of its own; returns the sessions and
/// the folder once the daemon knows it.
fn two_tabs(app: &App) -> (Vec<SessionInfo>, std::path::PathBuf) {
    let folder = app.root().join("work-here");
    std::fs::create_dir_all(&folder).unwrap();
    app.key("ctrl+shift+t");
    app.wait_layout("two tabs", |l| l.windows()[0].terminals() == 2);
    app.command(&format!("cd {}", folder.display()));
    let sessions = wait_until("the folder known", SOON, || {
        app.sessions().filter(|s| s.len() == 2 && s.iter().any(|s| Path::new(&s.cwd.0).ends_with("work-here")))
    });
    (sessions, folder)
}

fn all_gone(app: &App) {
    wait_until("every process of molf gone", SOON, || {
        (app.daemons().is_empty() && app.workers().is_empty() && app.holders().is_empty()).then_some(())
    });
}

/// `SIGTERM` to everything at once, the window too, as a reboot ends a
/// session; then `molf`: the same sessions, in the same folders, in the
/// same tabs. A session closed by the person before does not come back; one
/// whose shell had just exited does — its ten seconds had not passed.
#[test]
fn a_reboot_brings_the_tabs_back() {
    let mut app = App::launch();
    let (before, folder) = two_tabs(&app);
    // A third session, closed by the person: forgotten at once.
    let closed = match app.observer().call(Call::Spawn(molf_proto::Spawn {
        cwd: molf_proto::WirePath::new(app.root()),
        program: None,
        args: Vec::new(),
        cols: 80,
        rows: 24,
        name: None,
    })) {
        Some(CallResult::Spawned { session }) => session,
        other => panic!("no session: {other:?}"),
    };
    wait_until("its record", SOON, || on_disk(&app).contains(&closed.id.0).then_some(()));
    app.observer().call(Call::Kill { session: closed.id, incarnation: closed.incarnation, if_idle: false });
    wait_until("its record gone", SOON, || (!on_disk(&app).contains(&closed.id.0)).then_some(()));

    let everything = everything(&app);
    signal_all(&everything, libc::SIGTERM);
    app.kill_window();
    all_gone(&app);
    assert_eq!(on_disk(&app), ids(&before), "what is on disk after the reboot");

    app.relaunch();
    let after = wait_until("the sessions back", STARTUP, || app.sessions().filter(|s| s.len() == before.len()));
    assert_eq!(ids(&after), ids(&before), "the same ids");
    let moved = after.iter().find(|s| Path::new(&s.cwd.0).ends_with("work-here")).expect("the one in the folder");
    assert_eq!(Path::new(&moved.cwd.0), folder.canonicalize().unwrap());
    let layout = app.wait_layout("both tabs", |l| l.windows()[0].terminals() == 2);
    assert_eq!(layout.sessions().iter().map(|s| s.id).collect::<BTreeSet<_>>(), ids(&before));
    // A fresh shell, in its folder.
    app.command("echo here-$((40+2))");
    app.wait_output("here-42", SOON);
}

/// A power cut: `kill -9` of everything. What was written in the seconds
/// before is what comes back.
#[test]
fn a_power_cut_brings_back_what_was_written() {
    let mut app = App::launch();
    let (before, _) = two_tabs(&app);
    written(&app, &before);
    signal_all(&everything(&app), libc::SIGKILL);
    app.kill_window();
    all_gone(&app);
    app.relaunch();
    let after = wait_until("the sessions back", STARTUP, || app.sessions().filter(|s| s.len() == before.len()));
    assert_eq!(ids(&after), ids(&before));
    assert!(after.iter().any(|s| Path::new(&s.cwd.0).ends_with("work-here")), "{after:?}");
}

/// `molf --stop` with no daemon running starts one only to stop it: that
/// one brings nothing back — no shell is started to be hung up — and the
/// records stay for the next `molf`.
#[test]
fn molf_stop_with_no_daemon_starts_no_shells() {
    let mut app = App::launch();
    let (before, _) = two_tabs(&app);
    written(&app, &before);
    signal_all(&everything(&app), libc::SIGKILL);
    app.kill_window();
    all_gone(&app);

    let stop = app.spawn_molf(&["--stop"]);
    holds("no holder starts", Duration::from_secs(3), || app.holders().is_empty());
    drop(stop);
    all_gone(&app);
    assert_eq!(on_disk(&app), ids(&before), "the records stay");
    app.relaunch();
    let after = wait_until("the sessions back", STARTUP, || app.sessions().filter(|s| s.len() == before.len()));
    assert_eq!(ids(&after), ids(&before));
}

/// Shut down daemon, then `molf`: the tabs are back. With
/// `sessions.restore: false` the next `molf` starts empty, and the layout
/// it writes names no session that is not there.
#[test]
fn shut_down_daemon_brings_the_tabs_back_unless_restore_is_off() {
    let mut app = App::launch();
    let (before, _) = two_tabs(&app);
    shut_down(&mut app);
    assert_eq!(on_disk(&app), ids(&before));
    app.relaunch();
    let after = wait_until("the sessions back", STARTUP, || app.sessions().filter(|s| s.len() == before.len()));
    assert_eq!(ids(&after), ids(&before));
    app.wait_layout("both tabs", |l| l.windows()[0].terminals() == 2);

    std::fs::write(
        app.dirs.daemon_file(),
        r#"{ "terminal": { "shell": "/bin/sh" }, "sessions": { "restore": false, "keep_output": false } }"#,
    )
    .unwrap();
    wait_until("the records deleted on the reread", SOON, || on_disk(&app).is_empty().then_some(()));
    shut_down(&mut app);
    app.relaunch();
    let fresh = wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    assert!(ids(&fresh).is_disjoint(&ids(&before)), "nothing came back: {fresh:?}");
    let layout = app.wait_layout("a layout of what is there", |l| !l.sessions().is_empty());
    let named: BTreeSet<u64> = layout.sessions().iter().map(|s| s.id).collect();
    assert!(named.is_subset(&ids(&fresh)), "tabs of sessions that are gone: {named:?} vs {fresh:?}");
}

/// The palette's Shut down daemon with shells only: no question.
fn shut_down(app: &mut App) {
    app.key("ctrl+shift+p");
    app.x.type_text(app.main_window(), "Shut down daemon");
    app.key("Return");
    let status = app.wait_window_exit(SOON);
    assert!(status.success(), "the window exits with {status:?}");
    all_gone(app);
}
