//! Another computer in the window (plan/remote.md, step 5), against an
//! `sshd` of the test's own on this machine: the window reaches it through
//! the system's `ssh`, `molf-server proxy` there starts a daemon of its own,
//! a session of that daemon shows up in the window's list beside this
//! machine's, typing in its tab reaches its shell, `windows.json` names
//! the computer, and that daemon stopping closes nothing here.

use live::{
    SOON, STARTUP,
    app::{App, Options, server_binary},
    nonce,
    observer::Observer,
    ssh::{HOST, Sshd},
    wait_until,
};
use molf_proto::{Call, CallResult, Spawn, WirePath};

#[test]
fn remote() {
    let far_root = std::path::PathBuf::from(format!("/tmp/molf-far-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&far_root);
    std::fs::create_dir_all(&far_root).unwrap();
    let sshd = Sshd::start(&far_root, &server_binary());
    let app = App::launch_with(Options {
        settings: Some(format!(r#"{{ "computers": ["{HOST}"] }}"#)),
        path_prepend: Some(sshd.bin.clone()),
        ..Options::default()
    });

    // The proxy over there started a daemon on the far side's directories.
    wait_until("a daemon over ssh", STARTUP, || sshd.dirs.socket().exists().then_some(()));
    let mut there = Observer::new(sshd.dirs.socket());
    let marker = format!("far-{}", nonce());
    let spawn = Spawn {
        cwd: WirePath::new(&sshd.home),
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), format!("echo {marker}; exec sh")],
        cols: 80,
        rows: 24,
        name: None,
        colors: None,
        palette: None,
    };
    let Some(CallResult::Spawned { session }) = there.call(Call::Spawn(spawn)) else { panic!("no session over there") };

    // In the window's list beside this machine's one; ctrl-2 is the second
    // row, the far computer's coming after this one's.
    wait_until("the far session in the list", SOON, || {
        app.names(&live::named(live::role::LIST_ITEM, &session.name)).first().cloned()
    });
    app.key("ctrl+2");
    app.wait_terminal_line(&marker);

    // Typed in the window, run over there.
    let typed = format!("typed-{}", nonce());
    app.command(&format!("echo {typed}"));
    wait_until("the line over there", SOON, || {
        there.screen(session.id).filter(|screen| screen.lines().any(|l| l.trim() == typed))
    });

    // For a person to look at: one list, the far session with its
    // computer's name (D211).
    if let Some(dir) = std::env::var_os("MOLF_LIVE_SHOTS") {
        let _ = app.x.screenshot(&std::path::Path::new(&dir).join("remote-list.png"));
    }

    // The layout names the computer, so the next start finds it by name.
    wait_until("windows.json naming the computer", SOON, || {
        let text = std::fs::read_to_string(app.dirs.windows_state_file()).ok()?;
        text.contains(&format!("\"{HOST}\"")).then_some(())
    });
    // Stopped over there on purpose: this window stays, and nothing is
    // started here in its place.
    let local = app.daemons();
    there.shutdown();
    wait_until("the far daemon gone", SOON, || (!sshd.dirs.socket().exists()).then_some(()));
    live::holds("the window and this machine's daemon stay", std::time::Duration::from_secs(2), || {
        app.windows_processes().len() == 1 && app.daemons() == local
    });
    // Said at the foot of the list, with a way back (D211).
    app.wait_for(&live::named(live::role::BUTTON, &format!("{HOST}: Stopped")), SOON);
    if let Some(dir) = std::env::var_os("MOLF_LIVE_SHOTS") {
        let _ = app.x.screenshot(&std::path::Path::new(&dir).join("remote-stopped.png"));
    }
    drop(app);
    drop(sshd);
    let _ = std::fs::remove_dir_all(&far_root);
}

/// A key behind a passphrase (D201): `ssh` asks through the window's
/// `SSH_ASKPASS` — `molf` itself, in a small window of its own — and with
/// the passphrase typed there the computer is reached.
#[test]
fn a_passphrase_is_asked_in_a_window() {
    let far_root = std::path::PathBuf::from(format!("/tmp/molf-far-p-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&far_root);
    std::fs::create_dir_all(&far_root).unwrap();
    let sshd = Sshd::start_with(&far_root, &server_binary(), "open-sesame");
    let app = App::launch_with(Options {
        settings: Some(format!(r#"{{ "computers": ["{HOST}"] }}"#)),
        path_prepend: Some(sshd.bin.clone()),
        ..Options::default()
    });
    // The question's window: molf's own, titled for it.
    let window =
        wait_until("the question's window", STARTUP, || app.x.windows_named("molf: ssh asks").first().copied());
    app.x.focus(window);
    app.x.command(window, "open-sesame");
    wait_until("a daemon over ssh", STARTUP, || sshd.dirs.socket().exists().then_some(()));
    drop(app);
    drop(sshd);
    let _ = std::fs::remove_dir_all(&far_root);
}
