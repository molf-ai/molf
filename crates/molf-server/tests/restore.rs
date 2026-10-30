//! Sessions that come back from disk (plan restore.md, D327–D336): a daemon
//! in this process stops — Shut down daemon, a logout's `SIGTERM` — and the
//! next one on the same directories brings the sessions back with the same
//! ids and names, their last output in the engine under a `Restored` mark,
//! and a fresh shell. The keyring is a stand-in (`MemoryKeys`).

mod common;

use std::{path::PathBuf, sync::Arc};

use common::*;
use molf_proto::*;
use molf_restore::{
    Key, KeyStore,
    keys::testing::{Answer, MemoryKeys},
};

fn key() -> Key {
    Key::from_bytes(&[7; 32]).unwrap()
}

/// A daemon on `temp` with `keys` as its keyring. A restored session starts
/// the configured shell: `sh`, not the person's login shell with its rc
/// files.
fn start_keeping(temp: tempfile::TempDir, keys: &Arc<MemoryKeys>) -> Daemon {
    let dirs = dirs_in(temp.path());
    if !dirs.daemon_file().exists() {
        std::fs::create_dir_all(&dirs.config).unwrap();
        let shell = serde_json::to_string(sh()).unwrap();
        std::fs::write(dirs.daemon_file(), format!(r#"{{ "terminal": {{ "shell": {shell} }} }}"#)).unwrap();
    }
    let keys: Arc<dyn KeyStore> = keys.clone();
    let hub = molf_server::run_in_process_keeping(
        dirs.clone(),
        holder(),
        Box::new(molf_server::SystemAddresses),
        molf_server::Timing::default(),
        Some(keys),
    )
    .expect("daemon");
    Daemon { hub, dirs, _temp: temp }
}

fn stop(daemon: Daemon) -> tempfile::TempDir {
    daemon.hub.stop();
    assert!(until(|| daemon.hub.has_left()), "the daemon did not leave");
    daemon.into_temp()
}

fn sessions(peer: &Peer) -> Vec<SessionInfo> {
    match peer.call(Call::ListSessions) {
        CallResult::Sessions { sessions } => sessions,
        other => panic!("{other:?}"),
    }
}

fn on_disk(daemon: &Daemon) -> Vec<PathBuf> {
    std::fs::read_dir(daemon.dirs.state.join("sessions"))
        .map(|dir| dir.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default()
}

/// A shell in `/tmp` named `name` that printed `<word>-done` — words the
/// line it was typed as does not hold.
fn shell_with(peer: &Peer, name: &str, word: &str) -> SessionInfo {
    let session = peer.spawn_program(&tmp(), Some(sh()), &[]);
    peer.ok(Call::Rename { session: session.id, name: Some(name.into()) });
    peer.type_line(&session, &format!("printf '%s-%s\\n' {word} done"));
    let mut screen = peer.attach(session.id);
    let printed = format!("{word}-done");
    assert!(peer.wait_for_text(session.id, &mut screen, &printed), "{}", text_of(&screen));
    session
}

/// Shut down daemon, then molf again: the same session — id, name — with
/// what it printed in the engine, a `Restored` mark under it with the time
/// it was written, and a shell that answers. Closing it then forgets it.
#[test]
fn a_shut_down_daemon_brings_the_sessions_back_with_their_output() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "kept", "before");
    daemon.hub.flush_sessions();
    drop(peer);
    let daemon = start_keeping(stop(daemon), &keys);

    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| (s.id, s.name.as_str())).collect::<Vec<_>>(), [(session.id, "kept")]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "before-done"), "{}", text_of(&screen));
    let marks = &screen.screen.marks;
    assert!(
        marks.iter().any(|mark| matches!(mark.1, MarkKind::Restored { written: Some(time) } if time > 1_700_000_000)),
        "{marks:?}"
    );
    peer.type_line(&after[0], "echo after-the-$((1+1))");
    assert!(peer.wait_for_text(session.id, &mut screen, "after-the-2"), "a fresh shell: {}", text_of(&screen));

    peer.ok(Call::Kill { session: session.id, incarnation: after[0].incarnation, if_idle: false });
    assert!(until(|| on_disk(&daemon).is_empty()), "closed, and still on disk: {:?}", on_disk(&daemon));
    assert_eq!(keys.created(), 0, "the key was there; none was made");
}

/// A session closed before the stop does not come back; one left open does.
#[test]
fn a_closed_session_does_not_come_back() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let gone = shell_with(&peer, "gone", "one");
    let kept = shell_with(&peer, "stays", "two");
    peer.ok(Call::Kill { session: gone.id, incarnation: gone.incarnation, if_idle: false });
    daemon.hub.flush_sessions();
    drop(peer);
    let daemon = start_keeping(stop(daemon), &keys);
    let after = sessions(&connect(&daemon));
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [kept.id]);
}

/// Without the key the sessions still come back — without their output,
/// the caption saying so — and the output on disk is left for a start when
/// the keyring answers.
#[test]
fn without_the_key_the_session_comes_back_and_its_output_stays_on_disk() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "locked", "secret");
    daemon.hub.flush_sessions();
    drop(peer);
    let output = daemon.dirs.state.join("sessions").join(format!("{:x}", session.id.0)).join("output.bin");
    assert!(output.is_file());
    let sealed = std::fs::read(&output).unwrap();
    assert!(!sealed.windows(11).any(|w| w == b"secret-done"), "the output is not readable on disk");

    keys.answer(Answer::Locked);
    let daemon = start_keeping(stop(daemon), &keys);
    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [session.id]);
    let screen = peer.attach(session.id);
    assert!(!text_of(&screen).contains("secret-done"));
    assert!(
        screen.screen.marks.iter().any(|mark| mark.1 == MarkKind::Restored { written: None }),
        "{:?}",
        screen.screen.marks
    );
    assert_eq!(std::fs::read(&output).unwrap(), sealed, "left as it was");
    assert_eq!(keys.created(), 0, "a locked keyring never gets a new key");
}

/// `sessions.restore: false`: what was written goes, nothing more is
/// written, and the next daemon starts empty.
#[test]
fn with_restore_off_nothing_comes_back() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    shell_with(&peer, "first", "x");
    daemon.hub.flush_sessions();
    assert!(!on_disk(&daemon).is_empty());
    peer.ok(Call::EditDaemonSettings {
        edits: vec![SettingEdit { path: vec!["sessions".into(), "restore".into()], value: Some(false.into()) }],
    });
    assert!(until(|| on_disk(&daemon).is_empty()), "the records stayed: {:?}", on_disk(&daemon));
    shell_with(&peer, "second", "y");
    daemon.hub.flush_sessions();
    assert!(on_disk(&daemon).is_empty(), "written while off");
    drop(peer);
    let daemon = start_keeping(stop(daemon), &keys);
    assert!(sessions(&connect(&daemon)).is_empty());
}

#[cfg(unix)]
/// A `SIGTERM` from a logout: the last output is written, and the sessions
/// are left as a crash leaves them. When their holders are gone too — the
/// reboot — the next daemon brings them back from disk.
#[test]
fn after_a_reboot_the_sessions_come_back_from_disk() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "rebooted", "rebooting");
    drop(peer);
    let holder = holder_pids(&daemon);
    daemon.hub.terminated();
    assert!(until(|| daemon.hub.has_left()));
    // What the reboot does to the holders.
    for pid in holder {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    let daemon = start_keeping(daemon.into_temp(), &keys);
    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [session.id]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "rebooting-done"), "{}", text_of(&screen));
}

/// D330: a locked keyring is "attention" about Keep recent output with
/// Unlock… first; the unlock — here the stand-in's — takes it away, and the
/// key is then made, as the keyring said plainly there was none.
#[test]
fn a_locked_keyring_is_attention_until_it_is_unlocked() {
    let keys = Arc::new(MemoryKeys::new(Answer::Locked));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let CallResult::State(state) = peer.call(Call::Subscribe) else { panic!("no state") };
    let [condition] = state.conditions.as_slice() else { panic!("{:?}", state.conditions) };
    assert_eq!(condition.kind, ConditionKind::HistoryKeyringLocked);
    assert_eq!(condition.level, Level::Attention);
    assert_eq!(
        condition.about.as_ref().map(|about| about.key.clone()),
        Some(vec!["sessions".into(), "keep_output".into()])
    );
    assert!(matches!(&condition.remedies[0], Remedy::Command { id, .. } if id == "daemon::UnlockKeyring"));
    assert!(condition.remedies.iter().any(|r| matches!(r, Remedy::Set { label: SetLabel::TurnOff, .. })));

    peer.ok(Call::UnlockKeyring);
    assert!(until(|| daemon.hub.conditions().is_empty()), "{:?}", daemon.hub.conditions());
    assert_eq!(keys.created(), 1);
}

/// Turn off in "Problems" is `sessions.keep_output: false`: the condition
/// goes, and so does the output on disk; the records stay.
#[test]
fn turning_output_off_takes_the_condition_and_the_output_away() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "out", "z");
    daemon.hub.flush_sessions();
    let dir = daemon.dirs.state.join("sessions").join(format!("{:x}", session.id.0));
    assert!(dir.join("output.bin").is_file());
    keys.answer(Answer::Locked);
    let shell = serde_json::to_string(sh()).unwrap();
    std::fs::write(daemon.dirs.daemon_file(), format!(r#"{{ "terminal": {{ "shell": {shell} }}, "name": "reread" }}"#))
        .unwrap();
    assert!(until(|| !daemon.hub.conditions().is_empty()), "the locked keyring is said on a reread");

    peer.ok(Call::EditDaemonSettings {
        edits: vec![SettingEdit { path: vec!["sessions".into(), "keep_output".into()], value: Some(false.into()) }],
    });
    assert!(until(|| daemon.hub.conditions().is_empty()), "{:?}", daemon.hub.conditions());
    assert!(until(|| !dir.join("output.bin").exists()), "the output stayed");
    assert!(dir.join("record.json").is_file());
}

/// A daemon with no keyring at all on a host without a desktop says so
/// only beside the setting: `Info`, nothing in the icon (D330).
#[test]
fn no_keyring_without_a_desktop_is_only_a_fact() {
    let keys = Arc::new(MemoryKeys::new(Answer::NoStore));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let conditions = daemon.hub.conditions();
    let [condition] = conditions.as_slice() else { panic!("{conditions:?}") };
    assert_eq!((condition.kind.clone(), condition.level), (ConditionKind::HistoryNoKeyring, Level::Info));
    assert!(condition.remedies.is_empty());
}

#[cfg(unix)]
fn holder_pids(daemon: &Daemon) -> Vec<i32> {
    let out = std::process::Command::new("pgrep").arg("-f").arg(daemon.dirs.holders()).output().expect("pgrep");
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|pid| pid.trim().parse().ok()).collect()
}
