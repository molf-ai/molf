//! A daemon of another build on this machine (D204): the window does not
//! speak to it — it would not understand a word — but names both builds and
//! says so at the foot of the list (D211); its "Restart" stops that daemon
//! and starts this one, whose window then works as usual.

use std::process::{Command, Stdio};

use live::{
    SOON, STARTUP,
    app::{App, Options, server_binary},
    role, wait_until,
};

#[test]
fn other_build() {
    let mut app = App::bare(Options::default());
    let started = Command::new(server_binary())
        .arg("daemon")
        .args(app.dirs.as_args())
        .stdin(Stdio::null())
        .status()
        .expect("molf-server runs");
    assert!(started.success());
    wait_until("the first daemon", STARTUP, || app.dirs.socket().exists().then_some(()));
    let old = std::fs::read_to_string(app.dirs.lock()).unwrap();
    // As an update leaves it: a daemon that says it is another build.
    std::fs::write(app.dirs.build_file(), "a1b2c3d\n").unwrap();

    app.relaunch();
    let host = molf_platform::host::name().to_string();
    let line = live::named(role::BUTTON, &format!("{host}: Version mismatch"));
    wait_until("the line", STARTUP, || (!app.all(&line).is_empty()).then_some(()));
    // Nothing was started there. The old daemon may also have left by now
    // on its own — nobody stayed connected to it (DM3).
    assert!(app.observer().sessions().unwrap_or_default().is_empty(), "the window spawned nothing there");

    let (x, y) = live::centre(app.locate(1, &line));
    app.x.move_to(x, y);
    app.x.click(1, 1);
    let restart = live::named(role::BUTTON, "Restart");
    wait_until("the question", SOON, || (!app.all(&restart).is_empty()).then_some(()));
    let (x, y) = live::centre(app.locate(1, &restart));
    app.x.move_to(x, y);
    app.x.click(1, 1);
    wait_until("a daemon of this build", SOON, || {
        let pid = std::fs::read_to_string(app.dirs.lock()).ok()?;
        let build = std::fs::read_to_string(app.dirs.build_file()).ok()?;
        (pid != old && build.trim() != "a1b2c3d").then_some(())
    });
    // And the window is a window again: a terminal answers.
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.command("echo after-restart");
    app.wait_output("after-restart", SOON);
}
