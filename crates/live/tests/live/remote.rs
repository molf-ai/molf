//! Another host in the window (spec/remote.md RM4), against an
//! `sshd` of the test's own on this machine: the window reaches it through
//! the system's `ssh`, `molf-server proxy` there starts a daemon of its own,
//! a session of that daemon shows up in the window's list beside this
//! machine's, typing in its tab reaches its shell, `windows.json` names
//! the host, and that daemon stopping closes nothing here.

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
    // The far side calls itself by its daemon.json (D218): without it, it
    // would be this machine's hostname, the test running on one machine.
    std::fs::create_dir_all(sshd.dirs.daemon_file().parent().unwrap()).unwrap();
    std::fs::write(sshd.dirs.daemon_file(), format!(r#"{{ "name": "{HOST}" }}"#)).unwrap();
    let app = App::launch_with(Options {
        settings: Some(format!(r#"{{ "hosts": ["{HOST}"] }}"#)),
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
    };
    let Some(CallResult::Spawned { session }) = there.call(Call::Spawn(spawn)) else { panic!("no session over there") };

    // In the window's list beside this machine's one; ctrl-2 is the second
    // row, the far host's coming after this one's.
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
    // host's name (D211).
    if let Some(dir) = std::env::var_os("MOLF_LIVE_SHOTS") {
        let _ = app.x.screenshot(&std::path::Path::new(&dir).join("remote-list.png"));
    }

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
    // Said at the foot of the list, with a way back (D211).
    app.wait_for(&live::named(live::role::BUTTON, &format!("{HOST}: Not connected")), SOON);
    if let Some(dir) = std::env::var_os("MOLF_LIVE_SHOTS") {
        let _ = app.x.screenshot(&std::path::Path::new(&dir).join("remote-stopped.png"));
    }
    drop(app);
    drop(sshd);
    let _ = std::fs::remove_dir_all(&far_root);
}

/// A key behind a passphrase (D201, D213): `ssh` asks through the window's
/// `SSH_ASKPASS` — `molf` itself, handing the question to the window — and
/// the window asks it in a sheet: "Passphrase for …", typed there, the
/// host is reached. Cancel instead is "Action needed" at the foot of
/// the list, and no question comes back by itself.
#[test]
fn a_passphrase_is_asked_in_a_window() {
    let far_root = std::path::PathBuf::from(format!("/tmp/molf-far-p-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&far_root);
    std::fs::create_dir_all(&far_root).unwrap();
    let sshd = Sshd::start_with(&far_root, &server_binary(), "open-sesame");
    let app = App::launch_with(Options { path_prepend: Some(sshd.bin.clone()), ..Options::default() });
    // Added once the window is up, as a person would: the question then
    // comes into a window that is already being used.
    std::fs::write(app.dirs.settings_file(), format!(r#"{{ "hosts": ["{HOST}"] }}"#)).unwrap();
    let connect = live::named(live::role::BUTTON, "Connect");
    let cancel = live::named(live::role::BUTTON, "Cancel");

    // Said no: the line at the foot, and the question stays away.
    app.wait_for(&cancel, STARTUP);
    if let Some(dir) = std::env::var_os("MOLF_LIVE_SHOTS") {
        let _ = app.x.screenshot(&std::path::Path::new(&dir).join("remote-ask.png"));
    }
    let (x, y) = live::centre(app.locate(1, &cancel));
    app.x.move_to(x, y);
    app.x.click(1, 1);
    let line = live::named(live::role::BUTTON, &format!("{HOST}: Action needed"));
    app.wait_for(&line, SOON);
    live::holds("no question by itself", std::time::Duration::from_secs(7), || app.all(&connect).is_empty());

    // Try again from the line's popover: asked again, answered, in.
    let (x, y) = live::centre(app.locate(1, &line));
    app.x.move_to(x, y);
    app.x.click(1, 1);
    let again = live::named(live::role::BUTTON, "Try again");
    app.wait_for(&again, SOON);
    let (x, y) = live::centre(app.locate(1, &again));
    app.x.move_to(x, y);
    app.x.click(1, 1);
    app.wait_for(&connect, STARTUP);
    app.x.type_text(app.main_window(), "open-sesame");
    app.key("Return");
    wait_until("a daemon over ssh", STARTUP, || sshd.dirs.socket().exists().then_some(()));
    drop(app);
    drop(sshd);
    let _ = std::fs::remove_dir_all(&far_root);
}

/// No server of this build over there, and the same system here (D212):
/// the window puts its own there over the same `ssh`, and the host is
/// reached without a word from the person.
#[test]
fn the_server_is_put_there() {
    let far_root = std::path::PathBuf::from(format!("/tmp/molf-far-i-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&far_root);
    std::fs::create_dir_all(&far_root).unwrap();
    let sshd = Sshd::start(&far_root, &server_binary());
    std::fs::remove_dir_all(sshd.home.join(".molf/server")).unwrap();
    let app = App::launch_with(Options {
        settings: Some(format!(r#"{{ "hosts": ["{HOST}"] }}"#)),
        path_prepend: Some(sshd.bin.clone()),
        ..Options::default()
    });
    wait_until("a daemon over ssh", STARTUP, || sshd.dirs.socket().exists().then_some(()));
    let build =
        String::from_utf8(std::process::Command::new(server_binary()).arg("version").output().unwrap().stdout).unwrap();
    let put = sshd.home.join(".molf/server").join(build.trim()).join("molf-server");
    assert_eq!(std::fs::read(&put).unwrap(), std::fs::read(server_binary()).unwrap(), "this build's, whole");
    drop(app);
    drop(sshd);
    let _ = std::fs::remove_dir_all(&far_root);
}

/// D228: a `molf-server` of this build installed over there — here, on
/// the far side's `PATH` only — is used as it is: no copy is put in
/// `~/.molf/server`, and no "Needs molf".
#[test]
fn an_installed_server_is_found() {
    let far_root = std::path::PathBuf::from(format!("/tmp/molf-far-n-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&far_root);
    std::fs::create_dir_all(&far_root).unwrap();
    let sshd = Sshd::start(&far_root, &server_binary());
    std::fs::remove_dir_all(sshd.home.join(".molf/server")).unwrap();
    let installed = far_root.join("installed");
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::copy(server_binary(), installed.join("molf-server")).unwrap();
    // A package puts the holder beside it (holders.md, step 7).
    std::fs::copy(server_binary().with_file_name("molf-hold"), installed.join("molf-hold")).unwrap();
    // Every command over there runs through the sshd's script: the
    // installed directory goes first on its PATH, as a package's would.
    let remote = far_root.join("ssh/remote");
    let script = std::fs::read_to_string(&remote).unwrap();
    let script = script.replacen(
        "\nexport HOME=",
        &format!("\nexport PATH='{}':\"$PATH\"\nexport HOME=", installed.display()),
        1,
    );
    std::fs::write(&remote, script).unwrap();
    let app = App::launch_with(Options {
        settings: Some(format!(r#"{{ "hosts": ["{HOST}"] }}"#)),
        path_prepend: Some(sshd.bin.clone()),
        ..Options::default()
    });
    wait_until("a daemon over ssh", STARTUP, || sshd.dirs.socket().exists().then_some(()));
    assert!(!sshd.home.join(".molf/server").exists(), "nothing was put there");
    drop(app);
    drop(sshd);
    let _ = std::fs::remove_dir_all(&far_root);
}

/// D214: which host recognises is the app's, on Microphone, with the
/// hosts to choose from; a daemon's pages do not hold it.
#[test]
fn runs_on_is_with_the_microphone() {
    let far_root = std::path::PathBuf::from(format!("/tmp/molf-far-v-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&far_root);
    std::fs::create_dir_all(&far_root).unwrap();
    let sshd = Sshd::start(&far_root, &server_binary());
    let app = App::launch_with(Options {
        settings: Some(format!(r#"{{ "hosts": ["{HOST}"] }}"#)),
        path_prepend: Some(sshd.bin.clone()),
        ..Options::default()
    });
    wait_until("a daemon over ssh", STARTUP, || sshd.dirs.socket().exists().then_some(()));
    let main = app.main_window();
    app.key("ctrl+shift+p");
    app.x.type_text(main, "Settings");
    app.key("Return");
    wait_until("the settings window", SOON, || (app.x_windows().len() == 2).then_some(()));
    // The settings window is not in the accessibility tree the test reads:
    // its page list is clicked where it is drawn.
    let settings = *app.x_windows().iter().find(|w| **w != main).unwrap();
    let at = app.x.geometry(settings).unwrap();
    app.x.move_to(at.0 + 82, at.1 + 220);
    app.x.click(1, 1);
    std::thread::sleep(std::time::Duration::from_millis(500));
    if let Some(dir) = std::env::var_os("MOLF_LIVE_SHOTS") {
        let _ = app.x.screenshot(&std::path::Path::new(&dir).join("settings-microphone.png"));
    }
    drop(app);
    drop(sshd);
    let _ = std::fs::remove_dir_all(&far_root);
}

/// Hosts in the settings (D219, D220) and "Add a host" (D221) on a
/// real display, for a person to look at: the far host's page, its
/// Devices, and a typo said with ssh's own words.
#[test]
fn the_hosts_in_the_settings() {
    let far_root = std::path::PathBuf::from(format!("/tmp/molf-far-c-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&far_root);
    std::fs::create_dir_all(&far_root).unwrap();
    let sshd = Sshd::start(&far_root, &server_binary());
    std::fs::create_dir_all(sshd.dirs.daemon_file().parent().unwrap()).unwrap();
    std::fs::write(sshd.dirs.daemon_file(), r#"{ "name": "studio" }"#).unwrap();
    let app = App::launch_with(Options {
        settings: Some(format!(r#"{{ "hosts": ["{HOST}"] }}"#)),
        path_prepend: Some(sshd.bin.clone()),
        ..Options::default()
    });
    wait_until("a daemon over ssh", STARTUP, || sshd.dirs.socket().exists().then_some(()));
    let main = app.main_window();
    let shot = |name: &str| {
        std::thread::sleep(std::time::Duration::from_millis(600));
        if let Some(dir) = std::env::var_os("MOLF_LIVE_SHOTS") {
            let _ = app.x.screenshot(&std::path::Path::new(&dir).join(name));
        }
    };

    // A typo: nothing is added, ssh says why.
    app.key("ctrl+shift+p");
    app.x.type_text(main, "Connect a host");
    app.key("Return");
    std::thread::sleep(std::time::Duration::from_millis(500));
    app.x.type_text(main, "no-such-host-anywhere");
    app.key("Return");
    // ssh has to give up on the name first.
    std::thread::sleep(std::time::Duration::from_secs(3));
    shot("add-host-failed.png");
    app.key("Escape");
    let settings_file = std::fs::read_to_string(app.dirs.settings_file()).unwrap();
    assert!(!settings_file.contains("no-such-host-anywhere"), "{settings_file}");

    app.key("ctrl+shift+p");
    app.x.type_text(main, "Settings");
    app.key("Return");
    wait_until("the settings window", SOON, || (app.x_windows().len() == 2).then_some(()));
    // Not in the accessibility tree: clicked where it is drawn.
    let settings = *app.x_windows().iter().find(|w| **w != main).unwrap();
    let at = app.x.geometry(settings).unwrap();
    // This host is open first, its five pages under it; the far one
    // comes after them, and opens into its own when chosen.
    app.x.move_to(at.0 + 82, at.1 + 484);
    app.x.click(1, 1);
    shot("settings-host.png");
    app.x.move_to(at.0 + 82, at.1 + 455);
    app.x.click(1, 1);
    shot("settings-devices.png");
    drop(app);
    drop(sshd);
    let _ = std::fs::remove_dir_all(&far_root);
}
