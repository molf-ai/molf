//! A daemon of another build on this machine (D204, D223, D286, holders.md).
//! One whose sessions have holders is replaced as the window starts, of
//! whatever protocol, without a question: the sessions stay, the same
//! programs in them. One of a build before holders — the record in its lock
//! says so — is the old case, once: the window does not speak to one of
//! another protocol; with no sessions it is replaced without a question,
//! with sessions the window asks where the terminal would be, and keeps the
//! line at the foot of the list (D211). "Restart" stops that daemon and
//! starts this one, whose window then works as usual.

use std::process::{Command, Stdio};

use molf_platform::running::{self, Daemon};

use live::{
    SOON, STARTUP,
    app::{App, Options, server_binary},
    nonce, procs, role, wait_until,
};

/// The daemon written down as another build's, as an update that changed
/// the protocol leaves it: its record in the lock names another build and
/// fingerprint (D242, D286). Its pid, returned.
fn pretend_other_build(app: &App) -> u32 {
    let Daemon::Running { pid, .. } = running::daemon(&app.dirs) else { panic!("no daemon to pretend with") };
    std::fs::write(app.dirs.lock(), running::record(pid, "a1b2c3d", "other")).unwrap();
    pid
}

fn wait_for_this_build(app: &App, old: u32) {
    wait_until("a daemon of this build", STARTUP, || match running::daemon(&app.dirs) {
        Daemon::Running { pid, build, .. } => (pid != old && build != "a1b2c3d").then_some(()),
        _ => None,
    });
}

#[test]
fn other_build_without_sessions() {
    let mut app = App::bare(Options::default());
    let started = Command::new(server_binary())
        .arg("daemon")
        .args(app.dirs.as_args())
        .stdin(Stdio::null())
        .status()
        .expect("molf-server runs");
    assert!(started.success());
    wait_until("the first daemon", STARTUP, || app.dirs.socket().exists().then_some(()));
    let old = pretend_other_build(&app);

    app.relaunch();
    wait_for_this_build(&app, old);
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.command("echo replaced-quietly");
    app.wait_output("replaced-quietly", SOON);
    let host = molf_platform::system::hostname().to_string();
    let line = live::named(role::BUTTON, &format!("{host}: Action needed"));
    assert!(app.all(&line).is_empty(), "nothing was asked");
}

#[test]
fn other_build_with_sessions() {
    let mut app = App::launch_with(Options::default());
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.kill_window();
    let old = pretend_other_build(&app);

    app.relaunch();
    let host = molf_platform::system::hostname().to_string();
    let line = live::named(role::BUTTON, &format!("{host}: Action needed"));
    wait_until("the line", STARTUP, || (!app.all(&line).is_empty()).then_some(()));
    // The question is in the window itself, not only behind the line.
    let restart = live::named(role::BUTTON, "Restart");
    wait_until("the question", SOON, || (!app.all(&restart).is_empty()).then_some(()));
    assert!(
        matches!(running::daemon(&app.dirs), Daemon::Running { pid, .. } if pid == old),
        "nothing was replaced by itself"
    );

    let (x, y) = live::centre(app.locate(1, &restart));
    app.x.move_to(x, y);
    app.x.click(1, 1);
    wait_for_this_build(&app, old);
    // And the window is a window again: a terminal answers.
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.command("echo after-restart");
    app.wait_output("after-restart", SOON);
}

/// D286: a daemon of another build that speaks this protocol — an update
/// that left the protocol alone — is joined as it is: no question, its
/// sessions kept, the daemon not replaced.
#[test]
fn other_build_same_protocol() {
    let mut app = App::launch_with(Options::default());
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.command("echo before-update");
    app.wait_output("before-update", SOON);
    app.kill_window();
    let Daemon::Running { pid, wire, .. } = running::daemon(&app.dirs) else { panic!("no daemon to pretend with") };
    std::fs::write(app.dirs.lock(), running::record(pid, "a1b2c3d", &wire)).unwrap();

    app.relaunch();
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.wait_output("before-update", SOON);
    let host = molf_platform::system::hostname().to_string();
    let line = live::named(role::BUTTON, &format!("{host}: Action needed"));
    assert!(app.all(&line).is_empty(), "nothing was asked");
    assert!(
        matches!(running::daemon(&app.dirs), Daemon::Running { pid: now, build, .. } if now == pid && build == "a1b2c3d"),
        "the daemon was kept"
    );
}

/// The daemon written down as another build's that keeps its sessions:
/// holders named in its record, and `wire` as its protocol.
fn pretend_other_build_with_holders(app: &App, wire: &str) -> u32 {
    let Daemon::Running { pid, holders, .. } = running::daemon(&app.dirs) else { panic!("no daemon to pretend with") };
    let holders = holders.expect("this build's daemon has holders");
    std::fs::write(app.dirs.lock(), running::record_with_holders(pid, "a1b2c3d", wire, &holders)).unwrap();
    pid
}

/// holders.md: a window started after an update replaces the daemon with
/// its own build, of another protocol or of this one, and the sessions
/// stay — the same program, the same screen — with nothing asked.
#[test]
fn other_build_with_holders_is_replaced_and_the_sessions_stay() {
    for wire in ["other", molf_proto::WIRE] {
        let mut app = App::launch_with(Options::default());
        wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
        let mark = format!("kept-{}", nonce());
        app.command(&format!("sh -c 'echo {mark}; sleep 600'"));
        app.wait_output(&mark, SOON);
        let sleeper = wait_until("the sleep", SOON, || procs::started_in(app.root(), &["sleep", "600"]).first().copied());
        let before = app.sessions().unwrap();
        app.kill_window();
        let old = pretend_other_build_with_holders(&app, wire);

        app.relaunch();
        wait_for_this_build(&app, old);
        let after = wait_until("the sessions", STARTUP, || app.sessions().filter(|s| s.len() == before.len()));
        assert_eq!(
            after.iter().map(|s| s.id).collect::<Vec<_>>(),
            before.iter().map(|s| s.id).collect::<Vec<_>>(),
            "the same sessions ({wire})"
        );
        assert!(procs::alive(sleeper), "the same program ({wire})");
        app.wait_output(&mark, SOON);
        let host = molf_platform::system::hostname().to_string();
        let line = live::named(role::BUTTON, &format!("{host}: Action needed"));
        assert!(app.all(&line).is_empty(), "nothing was asked ({wire})");
    }
}
