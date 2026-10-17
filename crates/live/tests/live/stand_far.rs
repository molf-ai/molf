//! The far side of the Windows stand's `hosts` step (`cargo xtask
//! windows-live hosts`, plan/windows.md slice 9): an `sshd` of this host,
//! which the stand reaches at 10.0.2.2 through QEMU, the key and the `ssh`
//! configuration for the stand's user written where the step copies them
//! from, a session started there once the stand's window has started a
//! daemon through it, and the line the window types in it read back here.

use std::{path::PathBuf, time::Duration};

use live::{observer::Observer, ssh::Sshd, wait_until};
use molf_proto::{Call, CallResult, Spawn, WirePath};

/// Long enough for the stand to build and start its window.
const STAND: Duration = Duration::from_secs(600);

/// What the locked key's host is asked, and the stand's test answers.
const PASSPHRASE: &str = "open-sesame";

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is the step's to set"))
}

#[test]
#[ignore = "run by `cargo xtask windows-live hosts`, beside the stand"]
fn far_side_for_the_windows_stand() {
    let out = PathBuf::from(var("MOLF_FAR_OUT"));
    let (name, typed) = (var("MOLF_FAR_NAME"), var("MOLF_FAR_TYPED"));
    let root = PathBuf::from(format!("/tmp/molf-far-win-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let sshd = Sshd::start(&root, &PathBuf::from(var("MOLF_FAR_SERVER")));
    std::fs::create_dir_all(sshd.dirs.daemon_file().parent().unwrap()).unwrap();
    std::fs::write(sshd.dirs.daemon_file(), format!(r#"{{ "name": "{}" }}"#, live::ssh::HOST)).unwrap();

    // The stand's `ssh` comes in from QEMU's side of the host's loopback.
    let config = std::fs::read_to_string(root.join("ssh/config")).unwrap();
    let port = config.lines().find_map(|line| line.trim().strip_prefix("Port ")).expect("a port").trim().to_string();
    let user = std::env::var("USER").unwrap_or_default();
    std::fs::create_dir_all(&out).unwrap();
    std::fs::copy(root.join("ssh/id"), out.join("id")).unwrap();
    // The same key behind a passphrase, for the host that is asked for one.
    live::ssh::locked_copy(&root.join("ssh/id"), &out.join("id-locked"), PASSPHRASE);
    let entry = |host: &str, key: &str| {
        format!(
            "Host {host}\r\n  HostName 10.0.2.2\r\n  Port {port}\r\n  User {user}\r\n  IdentityFile ~/.ssh/{key}\r\n  \
             IdentitiesOnly yes\r\n  StrictHostKeyChecking no\r\n  UserKnownHostsFile NUL\r\n  LogLevel ERROR\r\n"
        )
    };
    let config =
        entry(live::ssh::HOST, "molftest_id") + &entry(&format!("{}-locked", live::ssh::HOST), "molftest_locked");
    std::fs::write(out.join("config"), config).unwrap();
    std::fs::write(out.join("ready"), "").unwrap();

    wait_until("a daemon started over ssh from the stand", STAND, || sshd.dirs.socket().exists().then_some(()));
    let mut there = Observer::new(sshd.dirs.socket());
    let spawn = Spawn {
        cwd: WirePath::new(&sshd.home),
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), format!("echo {name}; exec sh")],
        cols: 80,
        rows: 24,
        name: Some(name.clone()),
        colors: None,
        palette: None,
    };
    let Some(CallResult::Spawned { session }) = there.call(Call::Spawn(spawn)) else { panic!("no session here") };
    let seen =
        live::poll(STAND, || there.screen(session.id).filter(|screen| screen.lines().any(|line| line.trim() == typed)));
    assert!(
        seen.is_some(),
        "the stand's line never came; the screen here:\n{}",
        there.screen(session.id).unwrap_or_default()
    );
}
