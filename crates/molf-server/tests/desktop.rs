//! Where the desktop is reaches new sessions from this machine's window
//! (D208): the values of its hello, the ones it left out taken out, and
//! nothing from a window elsewhere.
mod common;
use common::*;
use molf_proto::*;

/// This machine's window with `desktop`, or — `afar` — a window elsewhere,
/// whose role has no desktop to say (D234).
fn hello(desktop: &[(&str, &str)], afar: bool) -> ClientHello {
    let desktop = Some(desktop.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect());
    ClientHello::new("test-window", if afar { Role::WindowAfar } else { Role::Window { desktop } })
}

fn connect_with(daemon: &Daemon, hello: ClientHello) -> Peer {
    peer(molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, hello).unwrap())
}

/// The session's environment, as `env` prints it into a file.
fn session_env(peer: &Peer, dir: &std::path::Path) -> String {
    let out = dir.join(format!("env-{}", rand_suffix()));
    let script = format!("env > '{}'; sleep 30", out.display());
    let session = peer.spawn_program(dir, Some(common::sh()), &["-c", &script]);
    assert!(until(|| out.exists() && std::fs::metadata(&out).is_ok_and(|m| m.len() > 0)));
    std::thread::sleep(std::time::Duration::from_millis(100));
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
    std::fs::read_to_string(out).unwrap()
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
}

#[test]
fn a_new_session_starts_on_the_desktop_this_machines_window_named() {
    let daemon = start();
    let dir = tempfile::tempdir().unwrap();
    let window =
        connect_with(&daemon, hello(&[("WAYLAND_DISPLAY", "wayland-test-7"), ("NOT_A_DESKTOP_VAR", "x")], false));
    let env = session_env(&window, dir.path());
    assert!(env.contains("WAYLAND_DISPLAY=wayland-test-7\n"), "{env}");
    assert!(!env.contains("NOT_A_DESKTOP_VAR"), "only what the list names");
    assert!(!env.lines().any(|l| l.starts_with("DISPLAY=")), "a variable the window lacks is taken out");

    // A window from afar is not this machine's desktop.
    let afar = connect_with(&daemon, hello(&[("WAYLAND_DISPLAY", "elsewhere-1")], true));
    let env = session_env(&afar, dir.path());
    assert!(env.contains("WAYLAND_DISPLAY=wayland-test-7\n"), "the last window of this machine still counts");

    // The next window of this machine is the one new sessions follow.
    let next = connect_with(&daemon, hello(&[("DISPLAY", ":9")], false));
    let env = session_env(&next, dir.path());
    assert!(env.contains("DISPLAY=:9\n") && !env.contains("WAYLAND_DISPLAY="), "{env}");
}

/// The proxy's link is Unix's: on Windows the agent is a named pipe, the
/// same for every connection.
#[cfg(unix)]
#[test]
fn the_desk_agent_and_runtime_dir_reach_a_session_and_the_proxy_link_stands_in_for_a_missing_agent() {
    let daemon = start();
    let dir = tempfile::tempdir().unwrap();
    let link = daemon.dirs.ssh_agent_link();
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(dir.path().join("agent"), &link).unwrap();

    let desk = [
        ("WAYLAND_DISPLAY", "wayland-1"),
        ("XDG_RUNTIME_DIR", "/run/user/7"),
        ("SSH_AUTH_SOCK", "/run/user/7/gcr/ssh"),
    ];
    let window = connect_with(&daemon, hello(&desk, false));
    let env = session_env(&window, dir.path());
    assert!(env.contains("XDG_RUNTIME_DIR=/run/user/7\n"), "{env}");
    assert!(env.contains("SSH_AUTH_SOCK=/run/user/7/gcr/ssh\n"), "the desk's agent wins over the link: {env}");

    let window = connect_with(&daemon, hello(&[("WAYLAND_DISPLAY", "wayland-1")], false));
    let env = session_env(&window, dir.path());
    assert!(
        env.contains(&format!("SSH_AUTH_SOCK={}\n", link.display())),
        "a window without an agent leaves the link: {env}"
    );
}

/// D321: the tray asks where a window it starts should draw — the desktop
/// sessions start on. A daemon in a test has no session manager, so before
/// a window there is none.
#[test]
fn the_tray_is_told_the_desktop_sessions_start_on() {
    let daemon = start();
    let tray = connect_with(&daemon, ClientHello::new("test-tray", Role::Watcher));
    assert!(matches!(tray.call(Call::Desktop), CallResult::Desktop { desktop: None }));

    let window = connect_with(&daemon, hello(&[("WAYLAND_DISPLAY", "wayland-test-7")], false));
    // A round trip on the window's own connection: its hello is behind it.
    window.call(Call::RunningPrograms);
    let CallResult::Desktop { desktop: Some(desktop) } = tray.call(Call::Desktop) else { panic!("no desktop") };
    assert_eq!(desktop, [("WAYLAND_DISPLAY".to_string(), "wayland-test-7".to_string())]);
}
