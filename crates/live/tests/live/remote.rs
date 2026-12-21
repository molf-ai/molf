//! Another host in the window, against an
//! `sshd` of the test's own on this machine: the window reaches it through
//! the system's `ssh`, `molf-server proxy` there starts a daemon of its own,
//! a session of that daemon shows up in the window's list beside this
//! machine's, typing in its tab reaches its shell, `windows.json` names
//! the host, and that daemon stopping closes nothing here.

use live::{
    SOON, STARTUP,
    app::{App, Options, server_binary},
    named, nonce,
    observer::Observer,
    role,
    ssh::{HOST, Server, Sshd},
    wait_until,
};
use molf_proto::{Call, CallResult, Spawn, WirePath};

/// A window with `sshd`'s host in its settings.
fn with_host(sshd: &Sshd) -> App {
    App::launch_with(Options {
        settings: Some(format!(r#"{{ "hosts": ["{HOST}"] }}"#)),
        path_prepend: Some(sshd.bin.clone()),
        ..Options::default()
    })
}

#[test]
fn remote() {
    let sshd = Sshd::start(&server_binary(), Server::Put);
    // The far side calls itself by its daemon.json: without it, it
    // would be this machine's hostname, the test running on one machine.
    sshd.daemon_json(&format!(r#"{{ "name": "{HOST}" }}"#));
    let app = with_host(&sshd);

    // The proxy over there started a daemon on the far side's directories.
    sshd.wait_daemon();
    let mut there = Observer::new(sshd.dirs.clone());
    let marker = format!("far-{}", nonce());
    let spawn = Spawn {
        cwd: WirePath::new(&sshd.home),
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), format!("echo {marker}; exec sh")],
        cols: 80,
        rows: 24,
        name: None,
    };
    let Some(CallResult::Spawned { session }) = there.call(Call::Spawn(spawn)) else { panic!("no session over there") };

    // In the window's list beside this machine's one; ctrl-2 is the second
    // row, the far host's coming after this one's.
    app.wait_for(&named(role::LIST_ITEM, &session.name), SOON);
    app.key("ctrl+2");
    app.wait_terminal_line(&marker);

    // Typed in the window, run over there.
    let typed = format!("typed-{}", nonce());
    app.command(&format!("echo {typed}"));
    wait_until("the line over there", SOON, || {
        there.screen(session.id).filter(|screen| screen.lines().any(|l| l.trim() == typed))
    });

    // For a person to look at: one list, the far session with its
    // host's name.
    app.shot("remote-list");

    // The layout names the host, so the next start finds it by name.
    wait_until("windows.json naming the host", SOON, || {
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
    // Said on the Activity button, with a way back behind it.
    app.wait_for(&named(role::BUTTON, &format!("Activity: molf stopped on {HOST}")), SOON);
    app.shot("remote-stopped");
}

/// A key behind a passphrase: `ssh` asks through the window's
/// `SSH_ASKPASS` — `molf` itself, handing the question to the window — and
/// the window asks it in a sheet: "Passphrase for …", typed there, the
/// host is reached. Cancel instead is an entry of Activity, and no question
/// comes back by itself.
#[test]
fn a_passphrase_is_asked_in_a_window() {
    let sshd = Sshd::start_with(&server_binary(), Server::Put, "open-sesame");
    let app = App::launch_with(Options { path_prepend: Some(sshd.bin.clone()), ..Options::default() });
    // Added once the window is up, as a person would: the question then
    // comes into a window that is already being used.
    std::fs::write(app.dirs.settings_file(), format!(r#"{{ "hosts": ["{HOST}"] }}"#)).unwrap();
    let connect = named(role::BUTTON, "Connect");
    let cancel = named(role::BUTTON, "Cancel");

    // Said no: the Activity button says so, and the question stays away.
    app.wait_for(&cancel, STARTUP);
    app.shot("remote-ask");
    app.click(&cancel);
    let refused = named(role::BUTTON, &format!("Activity: Can't sign in to {HOST}"));
    app.wait_for(&refused, SOON);
    live::holds("no question by itself", std::time::Duration::from_secs(7), || app.all(&connect).is_empty());

    // Try again from the entry: asked again, answered, in.
    app.click(&refused);
    app.click(&named(role::BUTTON, "Try again"));
    app.wait_for(&connect, STARTUP);
    app.x.type_text(app.main_window(), "open-sesame");
    app.key("Return");
    sshd.wait_daemon();
}

/// No server of this build over there, and the same system here:
/// the window puts its own there over the same `ssh`, and the host is
/// reached without a word from the person.
#[test]
fn the_server_is_put_there() {
    let sshd = Sshd::start(&server_binary(), Server::Missing);
    let _app = with_host(&sshd);
    sshd.wait_daemon();
    assert_eq!(
        std::fs::read(sshd.put_server()).unwrap(),
        std::fs::read(server_binary()).unwrap(),
        "this build's, whole"
    );
}

/// A `molf-server` of this build installed over there — here, on
/// the far side's `PATH` only — is used as it is: no copy is put in
/// `~/.molf/server`, and no "Needs molf".
#[test]
fn an_installed_server_is_found() {
    let sshd = Sshd::start(&server_binary(), Server::Installed);
    let _app = with_host(&sshd);
    sshd.wait_daemon();
    assert!(!sshd.put_server().exists(), "nothing was put there");
}

/// Which host recognises is the app's, on Microphone, with the
/// hosts to choose from; a daemon's pages do not hold it. Only here: the
/// page lists the machine's real microphones.
#[test]
fn runs_on_is_with_the_microphone() {
    let sshd = Sshd::start(&server_binary(), Server::Put);
    // Two hosts that hear: with one there is nothing to choose.
    sshd.daemon_json(r#"{ "name": "studio", "voice": { "enabled": true } }"#);
    let app = with_host(&sshd);
    sshd.wait_daemon();
    let settings = app.open_settings();
    app.click_in(settings, &page("Microphone"));
    let runs_on = named(role::BUTTON, "Automatic");
    app.wait_for(&runs_on, SOON);
    app.shot("settings-microphone");

    app.click_in(settings, &runs_on);
    app.click_in(settings, &named("menu_item", "studio"));
    app.wait_for(&named(role::BUTTON, "studio"), SOON);
    let written = std::fs::read_to_string(app.dirs.settings_file()).unwrap();
    assert!(written.contains(&format!(r#""host": "{HOST}""#)), "{written}");

    app.click_in(settings, &page("Dictation"));
    app.wait_gone(&named(role::BUTTON, "studio"));
}

/// Hosts in the settings and "Add a host" on a real display: a typo is
/// said with ssh's own words and adds nothing; the far host's page and its
/// Devices open under its own name.
#[test]
fn the_hosts_in_the_settings() {
    let sshd = Sshd::start(&server_binary(), Server::Put);
    sshd.daemon_json(r#"{ "name": "studio" }"#);
    let app = with_host(&sshd);
    sshd.wait_daemon();

    app.palette("Connect a host");
    let connect = named(role::BUTTON, "Connect");
    app.wait_for(&connect, SOON);
    app.x.type_text(app.main_window(), "no-such-host-anywhere");
    app.key("Return");
    // ssh has to give up on the name first.
    app.wait_for(&named(role::BUTTON, "Try again"), STARTUP);
    app.shot("add-host-failed");
    app.key("Escape");
    app.wait_gone(&named("dialog", "Add a host"));
    let hosts = std::fs::read_to_string(app.dirs.settings_file()).unwrap();
    assert!(!hosts.contains("no-such-host-anywhere"), "{hosts}");

    let settings = app.open_settings();
    app.click_in(settings, &page("studio"));
    app.wait_for(&named(role::BUTTON, "Remove…"), SOON);
    app.shot("settings-host");
    app.click_in(settings, &page("Devices"));
    app.wait_for(&named(role::BUTTON, "Pair a phone"), SOON);
    app.shot("settings-devices");
}

/// A line of the settings window's sidebar.
fn page(name: &str) -> String {
    named(role::TAB, name)
}
