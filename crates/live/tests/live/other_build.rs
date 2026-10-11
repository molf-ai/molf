//! A daemon of another build on this machine (D204, D223): the window does
//! not speak to it — it would not understand a word. With no sessions it is
//! replaced as the window starts, without a question; with sessions the
//! window asks where the terminal would be, and keeps the line at the foot
//! of the list (D211). "Restart" stops that daemon and starts this one,
//! whose window then works as usual.

use std::process::{Command, Stdio};

use live::{
    SOON, STARTUP,
    app::{App, Options, server_binary},
    role, wait_until,
};

/// The daemon written down as another build's, as an update leaves it.
fn pretend_other_build(app: &App) -> String {
    let old = std::fs::read_to_string(app.dirs.lock()).unwrap();
    std::fs::write(app.dirs.build_file(), "a1b2c3d\n").unwrap();
    old
}

fn wait_for_this_build(app: &App, old: &str) {
    wait_until("a daemon of this build", STARTUP, || {
        let pid = std::fs::read_to_string(app.dirs.lock()).ok()?;
        let build = std::fs::read_to_string(app.dirs.build_file()).ok()?;
        (pid != old && build.trim() != "a1b2c3d").then_some(())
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
    wait_for_this_build(&app, &old);
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.command("echo replaced-quietly");
    app.wait_output("replaced-quietly", SOON);
    let host = molf_platform::host::name().to_string();
    let line = live::named(role::BUTTON, &format!("{host}: Version mismatch"));
    assert!(app.all(&line).is_empty(), "nothing was asked");
}

#[test]
fn other_build_with_sessions() {
    let mut app = App::launch_with(Options::default());
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.kill_window();
    let old = pretend_other_build(&app);

    app.relaunch();
    let host = molf_platform::host::name().to_string();
    let line = live::named(role::BUTTON, &format!("{host}: Version mismatch"));
    wait_until("the line", STARTUP, || (!app.all(&line).is_empty()).then_some(()));
    // The question is in the window itself, not only behind the line.
    let restart = live::named(role::BUTTON, "Restart");
    wait_until("the question", SOON, || (!app.all(&restart).is_empty()).then_some(()));
    assert_eq!(std::fs::read_to_string(app.dirs.lock()).unwrap(), old, "nothing was replaced by itself");

    let (x, y) = live::centre(app.locate(1, &restart));
    app.x.move_to(x, y);
    app.x.click(1, 1);
    wait_for_this_build(&app, &old);
    // And the window is a window again: a terminal answers.
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.command("echo after-restart");
    app.wait_output("after-restart", SOON);
}
