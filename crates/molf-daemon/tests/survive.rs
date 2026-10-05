mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use molf_platform::Dirs;
use molf_proto::*;

fn daemons(runtime: &Path) -> Vec<i32> {
    let listing = Command::new("ps").args(["-axo", "pid=,command="]).output().expect("ps");
    String::from_utf8_lossy(&listing.stdout)
        .lines()
        .filter(|line| line.contains("--daemon") && line.contains(runtime.to_str().unwrap()))
        .filter_map(|line| line.split_whitespace().next()?.parse().ok())
        .collect()
}

fn start_daemon(bin: &Path, dirs: &Dirs) -> Peer {
    Command::new(bin).arg("--daemon").args(dirs.as_args()).status().expect("molf --daemon");
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(connected) = molf_client::connect(&dirs.socket(), Encoding::MessagePack, "survive") {
            return peer(connected);
        }
        assert!(Instant::now() < deadline, "the daemon never answered");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "runs the built binary: MOLF_BIN=target/debug/molf"]
fn a_daemon_killed_with_sigkill_loses_no_program_and_no_screen() {
    let bin = PathBuf::from(std::env::var("MOLF_BIN").expect("MOLF_BIN names a built molf"));
    let temp = tempfile::Builder::new().prefix("molf-s").tempdir_in("/tmp").expect("temp dir");
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));

    let peer = start_daemon(&bin, &dirs);
    peer.ok(Call::RegisterGui);
    let session = peer.spawn_program(Path::new("/tmp"), Some("/bin/sh"), &[]);
    let mut replica = peer.attach(session.id);
    peer.type_line(&session, "echo mark-$((40+2)); vi_mode=off");
    assert!(peer.wait_for_text(session.id, &mut replica, "mark-42"));
    let [daemon] = daemons(&dirs.runtime)[..] else { panic!("one daemon") };
    drop(peer);

    unsafe { libc::kill(daemon, libc::SIGKILL) };
    let deadline = Instant::now() + WAIT;
    while daemons(&dirs.runtime).contains(&daemon) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }

    let peer = start_daemon(&bin, &dirs);
    peer.ok(Call::RegisterGui);
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
    let found = sessions.iter().find(|s| s.id == session.id).expect("the session came back");
    assert_eq!(found.incarnation, session.incarnation, "the same program, not a new one");
    assert!(!found.history_lost);
    let mut replica = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut replica, "mark-42"), "the screen came back");
    peer.type_line(found, "echo after-$((6*7))");
    assert!(peer.wait_for_text(session.id, &mut replica, "after-42"), "the shell still answers");

    peer.ok(Call::Shutdown);
    let deadline = Instant::now() + WAIT;
    while !daemons(&dirs.runtime).is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "runs the built binary for over half a minute: MOLF_BIN=target/debug/molf"]
fn a_binary_that_keeps_dying_hands_over_to_the_last_one_that_held() {
    let built = PathBuf::from(std::env::var("MOLF_BIN").expect("MOLF_BIN names a built molf"));
    let temp = tempfile::Builder::new().prefix("molf-r").tempdir_in("/tmp").expect("temp dir");
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let good = temp.path().join("good-molf");
    let bad = temp.path().join("bad-molf");
    std::fs::copy(&built, &good).unwrap();
    std::fs::copy(&built, &bad).unwrap();

    let peer = start_daemon(&good, &dirs);
    std::thread::sleep(Duration::from_secs(32));
    assert!(dirs.state.join("last-good").join("molf").exists(), "a daemon that held is kept");
    peer.ok(Call::Shutdown);
    let deadline = Instant::now() + WAIT;
    while !daemons(&dirs.runtime).is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }

    for _ in 0..3 {
        let peer = start_daemon(&bad, &dirs);
        let [daemon] = daemons(&dirs.runtime)[..] else { panic!("one daemon") };
        drop(peer);
        unsafe { libc::kill(daemon, libc::SIGKILL) };
        while daemons(&dirs.runtime).contains(&daemon) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    let peer = start_daemon(&bad, &dirs);
    assert!(matches!(peer.call(Call::SubscribeSessions), CallResult::Sessions { .. }));
    let problems = peer.wait_for(|update| match update {
        Update::Problems { problems } => Some(problems.clone()),
        _ => None,
    });
    assert!(problems.iter().flatten().any(|p| matches!(p, DaemonProblem::RolledBack { .. })), "{problems:?}");
    peer.ok(Call::Shutdown);
}

#[test]
fn a_paste_bigger_than_the_ptys_buffer_arrives_whole_and_input_goes_on() {
    let daemon = start();
    let desk = connect(&daemon);
    let script = "stty raw -echo; echo ready; sleep 1; head -c 60000 | wc -c | tr -d ' '; stty sane; read x; echo \"after-$x\"; sleep 30";
    let session = desk.spawn_program(daemon.dirs.state.parent().unwrap(), Some("/bin/sh"), &["-c", script]);
    let mut screen = desk.attach(session.id);
    assert!(desk.wait_for_text(session.id, &mut screen, "ready"), "{}", text_of(&screen));
    let paste: String = (0..).map(|n| format!("line {n:05} of a long prompt\n")).take(60000 / 28 + 1).collect();
    desk.client.input(
        session.id,
        session.incarnation,
        InputEvent::Paste { data: paste.as_bytes()[..60000].to_vec() },
    );
    assert!(desk.wait_for_text(session.id, &mut screen, "60000"), "{}", text_of(&screen));
    desk.type_line(&session, "ok");
    assert!(desk.wait_for_text(session.id, &mut screen, "after-ok"), "{}", text_of(&screen));
}
