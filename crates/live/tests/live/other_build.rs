//! A daemon of another build on this machine (D204, D286, DM20, D313): it
//! is replaced as the window starts, of whatever protocol, without a
//! question — the sessions stay, the same programs in them.

use std::process::{Command, Stdio};

use molf_platform::running::{self, Daemon};

use live::{
    SOON, STARTUP,
    app::{App, Options, server_binary},
    nonce, procs, role, wait_until,
};

/// The daemon written down as another build's, as an update leaves it:
/// its record in the lock names another build and `wire` as its protocol
/// (D242, D286). Its pid, returned.
fn pretend_other_build(app: &App, wire: &str) -> u32 {
    let Daemon::Running { pid, exe, .. } = running::daemon(&app.dirs) else { panic!("no daemon to pretend with") };
    let exe = exe.expect("the daemon names its program");
    std::fs::write(app.dirs.lock(), running::record(pid, "a1b2c3d", wire, &exe)).unwrap();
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
    let old = pretend_other_build(&app, "other");

    app.relaunch();
    wait_for_this_build(&app, old);
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.command("echo replaced-quietly");
    app.wait_output("replaced-quietly", SOON);
    let host = molf_platform::system::hostname().to_string();
    let line = live::named(role::BUTTON, &format!("{host}: Action needed"));
    assert!(app.all(&line).is_empty(), "nothing was asked");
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
        let sleeper =
            wait_until("the sleep", SOON, || procs::started_in(app.root(), &["sleep", "600"]).first().copied());
        let before = app.sessions().unwrap();
        app.kill_window();
        let old = pretend_other_build(&app, wire);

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
