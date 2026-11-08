//! Sessions that come back from disk (D327–D336, spec/daemon.md DM12–DM12e):
//! a daemon in this process stops — Shut down daemon, a logout's `SIGTERM`
//! — and the next one on the same directories brings the sessions back with
//! the same ids and names, their last output in the engine under a
//! `Restored` mark, and a fresh shell. The keyring is a stand-in
//! (`MemoryKeys`); the real Secret Service is the live layer's
//! (`crates/live`, `keyring`).

mod common;

use std::{path::PathBuf, sync::Arc, time::Duration};

use common::*;
use molf_client::ScreenReplica;
use molf_proto::{activity::Kind, *};
use molf_restore::{
    Key, KeyStore,
    keys::testing::{Answer, MemoryKeys},
};
use molf_server::Timing;

fn key() -> Key {
    Key::from_bytes(&[7; 32]).unwrap()
}

/// Writes come at once and an exit's grace is long: what a test wants
/// unless it is about either.
fn quick() -> Timing {
    Timing { write_interval: Duration::from_millis(100), ..Timing::default() }
}

/// A daemon on `temp` with `keys` as its keyring. A restored session starts
/// the configured shell: `sh`, not the person's login shell with its rc
/// files.
fn start_keeping(temp: tempfile::TempDir, keys: &Arc<MemoryKeys>) -> Daemon {
    start_keeping_timed(temp, keys, quick())
}

fn start_keeping_timed(temp: tempfile::TempDir, keys: &Arc<MemoryKeys>, timing: Timing) -> Daemon {
    let dirs = dirs_in(temp.path());
    if !dirs.daemon_file().exists() {
        write_daemon_json(&dirs, "");
    }
    let keys: Arc<dyn KeyStore> = keys.clone();
    let hub = molf_server::run_in_process_keeping(
        dirs.clone(),
        holder(),
        Box::new(molf_server::SystemAddresses),
        timing,
        Some(keys),
    )
    .expect("daemon");
    Daemon { hub, dirs, _temp: temp }
}

/// daemon.json with `sh` as the shell and `more` beside it.
fn write_daemon_json(dirs: &molf_platform::Dirs, more: &str) {
    std::fs::create_dir_all(&dirs.config).unwrap();
    let shell = serde_json::to_string(sh()).unwrap();
    let more = if more.is_empty() { String::new() } else { format!(", {more}") };
    std::fs::write(dirs.daemon_file(), format!(r#"{{ "terminal": {{ "shell": {shell} }}{more} }}"#)).unwrap();
}

fn stop(daemon: Daemon) -> tempfile::TempDir {
    daemon.hub.stop();
    assert!(until(|| daemon.hub.has_left()), "the daemon did not leave");
    daemon.into_temp()
}

/// The daemon left as a crash leaves; the next one on its directories.
fn crash(daemon: Daemon, keys: &Arc<MemoryKeys>) -> Daemon {
    daemon.hub.crash();
    assert!(until(|| daemon.hub.has_left()), "the daemon did not leave");
    start_keeping(daemon.into_temp(), keys)
}

fn sessions(peer: &Peer) -> Vec<SessionInfo> {
    match peer.call(Call::ListSessions) {
        CallResult::Sessions { sessions } => sessions,
        other => panic!("{other:?}"),
    }
}

fn session_dir(daemon: &Daemon, id: SessionId) -> PathBuf {
    daemon.dirs.state.join("sessions").join(format!("{:x}", id.0))
}

fn on_disk(daemon: &Daemon) -> Vec<PathBuf> {
    std::fs::read_dir(daemon.dirs.state.join("sessions"))
        .map(|dir| dir.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default()
}

fn record(daemon: &Daemon, id: SessionId) -> serde_json::Value {
    let text = std::fs::read(session_dir(daemon, id).join("record.json")).expect("a record");
    serde_json::from_slice(&text).unwrap()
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

/// The text of absolute row `row`, as the client holds it.
fn line(screen: &ScreenReplica, row: u64) -> String {
    screen
        .line_at(row)
        .map(|line| line.iter().map(|span| span.text.as_str()).collect::<String>().trim_end().to_string())
        .unwrap_or_default()
}

/// The first row from `from` on whose text holds `needle`.
fn row_of(screen: &ScreenReplica, from: u64, needle: &str) -> Option<u64> {
    (from..from + 200).find(|row| line(screen, *row).contains(needle))
}

fn restored_marks(screen: &ScreenReplica) -> Vec<(u64, Option<i64>)> {
    screen
        .screen
        .marks
        .iter()
        .map(|mark| match mark.1 {
            MarkKind::Restored { written } => (mark.0, written),
        })
        .collect()
}

/// Shut down daemon, then molf again: the same session — id, name — with
/// what it printed in the engine, a `Restored` mark under it with the time
/// it was written, and a shell that answers. Nothing is flushed by hand:
/// the stop writes the last output itself. Closing it then forgets it.
#[test]
fn a_shut_down_daemon_brings_the_sessions_back_with_their_output() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping_timed(temp_dir("molf-r"), &keys, Timing::default());
    let peer = connect(&daemon);
    let session = shell_with(&peer, "kept", "before");
    drop(peer);
    let daemon = start_keeping(stop(daemon), &keys);

    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| (s.id, s.name.as_str())).collect::<Vec<_>>(), [(session.id, "kept")]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "before-done"), "{}", text_of(&screen));
    let marks = restored_marks(&screen);
    assert!(matches!(marks.as_slice(), [(_, Some(time))] if *time > 1_700_000_000), "{marks:?}");
    peer.type_line(&after[0], "echo after-the-$((1+1))");
    assert!(peer.wait_for_text(session.id, &mut screen, "after-the-2"), "a fresh shell: {}", text_of(&screen));

    peer.ok(Call::Kill { session: session.id, incarnation: after[0].incarnation, if_idle: false });
    assert!(until(|| on_disk(&daemon).is_empty()), "closed, and still on disk: {:?}", on_disk(&daemon));
    assert_eq!(keys.created(), 0, "the key was there; none was made");
}

/// The mark sits on the blank row under the output that came back, a blank
/// row on either side of it and the fresh shell below; a second restore
/// keeps the first mark on its row, with its time, and puts its own under
/// what came since.
#[test]
fn each_restore_marks_the_blank_row_under_what_came_back() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "twice", "first");
    drop(peer);
    let daemon = start_keeping(stop(daemon), &keys);

    let peer = connect(&daemon);
    let info = sessions(&peer).remove(0);
    let mut screen = peer.attach(session.id);
    peer.type_line(&info, "echo second-$((2+2))");
    assert!(peer.wait_for_text(session.id, &mut screen, "second-4"), "{}", text_of(&screen));
    let [(first, Some(first_time))] = restored_marks(&screen)[..] else { panic!("{:?}", restored_marks(&screen)) };
    assert!(row_of(&screen, 0, "first-done").is_some_and(|row| row < first - 1), "{}", text_of(&screen));
    for row in [first - 1, first, first + 1] {
        assert_eq!(line(&screen, row), "", "row {row} is blank: {}", text_of(&screen));
    }
    let typed = row_of(&screen, first, "second-4").expect("the new shell's output");
    assert!(typed > first + 1, "the shell starts under the mark");
    drop(peer);

    let daemon = start_keeping(stop(daemon), &keys);
    let peer = connect(&daemon);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "second-4"), "{}", text_of(&screen));
    let marks = restored_marks(&screen);
    let [(again, Some(again_time)), (latest, Some(latest_time))] = marks[..] else { panic!("{marks:?}") };
    assert_eq!(again_time, first_time, "the first mark keeps its time");
    assert!(latest_time >= first_time);
    assert!(row_of(&screen, 0, "first-done").is_some_and(|row| row < again));
    assert!(row_of(&screen, again, "second-4").is_some_and(|row| row < latest), "{}", text_of(&screen));
    assert_eq!((line(&screen, again), line(&screen, latest)), (String::new(), String::new()));
}

/// The daemon crashes right after bringing a session back: the next one
/// takes it over from its holder with the history and the mark — the
/// holder had them from the first checkpoint, made after the prelude.
#[test]
fn a_crash_right_after_a_restore_keeps_the_history_and_the_mark() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "crashed", "kept");
    drop(peer);
    let daemon = start_keeping(stop(daemon), &keys);
    let daemon = crash(daemon, &keys);

    let peer = connect(&daemon);
    assert_eq!(sessions(&peer).iter().map(|s| s.id).collect::<Vec<_>>(), [session.id]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "kept-done"), "{}", text_of(&screen));
    assert!(matches!(restored_marks(&screen)[..], [(_, Some(_))]), "{:?}", screen.screen.marks);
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
    drop(peer);
    let daemon = start_keeping(stop(daemon), &keys);
    let after = sessions(&connect(&daemon));
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [kept.id]);
}

/// A program that ends by itself takes its record with it once the grace
/// is over; one that ends within the grace of a stop keeps its record —
/// its true one, name and folder, not one made up for a session gone.
#[test]
fn an_exit_deletes_the_record_after_the_grace_and_a_stop_within_it_keeps_it_whole() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let short = Timing { exit_grace: Duration::from_millis(300), ..quick() };
    let daemon = start_keeping_timed(temp_dir("molf-r"), &keys, short);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "leaving", "bye");
    assert!(until(|| session_dir(&daemon, session.id).join("output.bin").is_file()));
    peer.type_line(&session, "exit");
    assert!(until(|| !session_dir(&daemon, session.id).exists()), "the record outlived the grace");
    drop(peer);
    drop(daemon);

    // The last output stays marked until the stop writes it: written
    // then, through the session the writer held since the exit.
    let long = Timing { exit_grace: Duration::from_secs(60), write_interval: Duration::from_secs(60), ..quick() };
    let daemon = start_keeping_timed(temp_dir("molf-r"), &keys, long);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "named", "last");
    assert!(until(|| session_dir(&daemon, session.id).join("output.bin").is_file()));
    peer.type_line(&session, "exit");
    assert!(until(|| sessions(&peer).is_empty()), "the exit took the tab");
    drop(peer);
    let temp = stop(daemon);
    let daemon = start_keeping(temp, &keys);
    let record = record(&daemon, session.id);
    assert_eq!(record["name"], "named", "{record}");
    assert_eq!(record["cwd"], tmp().display().to_string(), "{record}");
    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| (s.id, s.name.as_str())).collect::<Vec<_>>(), [(session.id, "named")]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "last-done"), "{}", text_of(&screen));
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
    let output = session_dir(&daemon, session.id).join("output.bin");
    assert!(until(|| output.is_file()));
    drop(peer);
    let daemon_temp = stop(daemon);
    let sealed = std::fs::read(&output).unwrap();
    assert!(!sealed.windows(11).any(|w| w == b"secret-done"), "the output is not readable on disk");

    keys.answer(Answer::Locked);
    let daemon = start_keeping(daemon_temp, &keys);
    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [session.id]);
    let screen = peer.attach(session.id);
    assert!(!text_of(&screen).contains("secret-done"));
    assert_eq!(restored_marks(&screen).iter().map(|m| m.1).collect::<Vec<_>>(), [None]);
    assert_eq!(std::fs::read(&output).unwrap(), sealed, "left as it was");
    assert_eq!(keys.created(), 0, "a locked keyring never gets a new key");
}

/// A daemon whose start shows the keyring's password window itself, as at
/// a desktop (DM12b).
fn start_unlocking(temp: tempfile::TempDir, keys: &Arc<MemoryKeys>) -> Daemon {
    let dirs = dirs_in(temp.path());
    let keys: Arc<dyn KeyStore> = keys.clone();
    let hub = molf_server::run_in_process_unlocking(
        dirs.clone(),
        holder(),
        Box::new(molf_server::SystemAddresses),
        quick(),
        Some(keys),
        molf_server::Unlock::Always,
    )
    .expect("daemon");
    Daemon { hub, dirs, _temp: temp }
}

/// A session with output on disk, written by a daemon that then stopped.
fn written_and_stopped(keys: &Arc<MemoryKeys>, word: &str) -> (tempfile::TempDir, SessionInfo, PathBuf) {
    let daemon = start_keeping(temp_dir("molf-r"), keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "locked", word);
    let output = session_dir(&daemon, session.id).join("output.bin");
    assert!(until(|| output.is_file()));
    drop(peer);
    (stop(daemon), session, output)
}

/// The keyring locked after a reboot, with the key inside: the start shows
/// its password window rather than bring the sessions back bare, and they
/// come back with their output once it is answered — the wait marked for
/// the window meanwhile, and the mark gone after.
#[test]
fn a_locked_keyring_is_unlocked_at_the_start_and_the_output_comes_back() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let (temp, session, _) = written_and_stopped(&keys, "kept");

    keys.answer(Answer::LockedOver(key()));
    let daemon = start_unlocking(temp, &keys);
    assert!(!daemon.dirs.keyring_wait().exists(), "the wait is over, its mark gone");
    let peer = connect(&daemon);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "kept-done"), "{}", text_of(&screen));
    assert!(daemon.hub.conditions().is_empty(), "{:?}", daemon.hub.conditions());
    assert_eq!(keys.created(), 0, "the key that was locked inside, not a new one");
}

/// Nothing on disk, the keyring locked: the start does not wait, and
/// still unlocks it — what comes from now on is written down (D337).
#[test]
fn a_locked_keyring_is_unlocked_at_every_start_without_waiting() {
    let keys = Arc::new(MemoryKeys::new(Answer::LockedOver(key())));
    let temp = temp_dir("molf-r");
    write_daemon_json(&dirs_in(temp.path()), "");
    let daemon = start_unlocking(temp, &keys);
    assert!(until(|| daemon.hub.conditions().is_empty()), "{:?}", daemon.hub.conditions());
    let peer = connect(&daemon);
    let session = shell_with(&peer, "fresh", "new");
    assert!(until(|| session_dir(&daemon, session.id).join("output.bin").is_file()));
    assert_eq!(keys.created(), 0, "the key that was locked inside");
}

/// The person closes the password window: the sessions come back without
/// their output, which stays on disk untouched, and Unlock… is offered.
#[test]
fn a_dismissed_password_window_at_the_start_leaves_the_output_on_disk() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let (temp, session, output) = written_and_stopped(&keys, "kept");
    let sealed = std::fs::read(&output).unwrap();

    keys.answer(Answer::LockedOver(key()));
    keys.unlock_ends(Err(molf_restore::UnlockError::Dismissed));
    let daemon = start_unlocking(temp, &keys);
    let peer = connect(&daemon);
    let screen = peer.attach(session.id);
    assert!(!text_of(&screen).contains("kept-done"));
    assert_eq!(std::fs::read(&output).unwrap(), sealed, "left as it was");
    assert!(until(|| daemon.hub.conditions().iter().any(|c| c.kind == ConditionKind::HistoryKeyringLocked)));
}

/// While the start waits for the person, the window's mark is there; a
/// person who answers late still gets the output back.
#[test]
fn the_wait_for_the_keyring_is_marked_while_it_lasts() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let (temp, session, _) = written_and_stopped(&keys, "kept");
    keys.answer(Answer::LockedOver(key()));
    keys.unlock_takes(Duration::from_secs(2));
    let mark = dirs_in(temp.path()).keyring_wait();
    let starting = {
        let keys = keys.clone();
        std::thread::spawn(move || start_unlocking(temp, &keys))
    };
    assert!(until(|| mark.exists()), "the wait is not marked");
    let daemon = starting.join().unwrap();
    assert!(!mark.exists());
    let peer = connect(&daemon);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "kept-done"), "{}", text_of(&screen));
}

/// "Continue without history" in the window: the wait ends as if the
/// password window were closed — the output stays on disk, untouched.
#[test]
fn going_on_without_history_ends_the_wait() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let (temp, session, output) = written_and_stopped(&keys, "kept");
    let sealed = std::fs::read(&output).unwrap();
    keys.answer(Answer::LockedOver(key()));
    keys.unlock_takes(Duration::from_secs(60));
    let dirs = dirs_in(temp.path());
    let starting = {
        let keys = keys.clone();
        std::thread::spawn(move || start_unlocking(temp, &keys))
    };
    assert!(until(|| dirs.keyring_wait().exists()));
    let asked = std::time::Instant::now();
    std::fs::write(dirs.keyring_skip(), b"").unwrap();
    let daemon = starting.join().unwrap();
    assert!(asked.elapsed() < Duration::from_secs(5), "the wait went on: {:?}", asked.elapsed());
    assert!(!dirs.keyring_wait().exists() && !dirs.keyring_skip().exists(), "both marks gone");
    let screen = connect(&daemon).attach(session.id);
    assert!(!text_of(&screen).contains("kept-done"));
    assert_eq!(std::fs::read(&output).unwrap(), sealed, "left as it was");
}

/// A keyring that answers after the start's wait, with output on disk:
/// no password window of ours — answered, it would seal the new screen
/// over the old output (D337).
#[test]
fn a_slow_keyring_over_output_on_disk_gets_no_window_of_ours() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let (temp, _, output) = written_and_stopped(&keys, "kept");
    let sealed = std::fs::read(&output).unwrap();
    keys.answer(Answer::Slow(Duration::from_secs(3), Box::new(Answer::LockedOver(key()))));
    let daemon = start_unlocking(temp, &keys);
    assert!(until(|| daemon.hub.conditions().iter().any(|c| c.kind == ConditionKind::HistoryKeyringLocked)));
    assert_eq!(keys.unlocks(), 0);
    assert_eq!(std::fs::read(&output).unwrap(), sealed);
}

/// No default collection: nothing pops up at the start — no window, no
/// "attention" — only a fact beside the setting, with Create keyring….
#[test]
fn without_a_keyring_the_start_is_quiet() {
    let keys = Arc::new(MemoryKeys::new(Answer::NoCollection));
    let temp = temp_dir("molf-r");
    write_daemon_json(&dirs_in(temp.path()), "");
    let daemon = start_unlocking(temp, &keys);
    assert!(until(|| !daemon.hub.conditions().is_empty()));
    std::thread::sleep(Duration::from_millis(300));
    let conditions = daemon.hub.conditions();
    assert_eq!(
        conditions.iter().map(|c| (c.kind.clone(), c.need)).collect::<Vec<_>>(),
        [(ConditionKind::HistoryNoKeyring, Kind::Note)]
    );
    assert_eq!(keys.unlocks(), 0, "no window out of nowhere");
}

/// Sessions that come back without their output for want of a keyring
/// say so — "attention", once: dismissed, never again (D337).
#[test]
fn history_lost_for_want_of_a_keyring_is_said_until_dismissed() {
    let keys = Arc::new(MemoryKeys::new(Answer::NoCollection));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    shell_with(&peer, "bare", "lost");
    drop(peer);
    let temp = stop(daemon);

    let lost = |daemon: &Daemon| daemon.hub.conditions().iter().any(|c| c.kind == ConditionKind::HistoryLostNoKeyring);
    let daemon = start_unlocking(temp, &keys);
    assert!(until(|| lost(&daemon)), "{:?}", daemon.hub.conditions());
    let condition =
        daemon.hub.conditions().into_iter().find(|c| c.kind == ConditionKind::HistoryLostNoKeyring).unwrap();
    assert_eq!(condition.need, Kind::Action);
    assert_eq!(condition.remedies.last(), Some(&Remedy::Dismiss));
    let peer = connect(&daemon);
    peer.ok(Call::DismissCondition { kind: ConditionKind::HistoryLostNoKeyring });
    assert!(until(|| !lost(&daemon)));
    assert!(!matches!(peer.call(Call::DismissCondition { kind: ConditionKind::HistoryKeyringLocked }), CallResult::Ok));
    drop(peer);

    let daemon = start_unlocking(stop(daemon), &keys);
    assert!(until(|| !daemon.hub.conditions().is_empty()));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!lost(&daemon), "dismissed for good");
}

/// `sessions.restore: false`: what was written goes, nothing more is
/// written, and the next daemon starts empty.
#[test]
fn with_restore_off_nothing_comes_back() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    shell_with(&peer, "first", "x");
    assert!(until(|| !on_disk(&daemon).is_empty()));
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

/// Turned on again, every session that runs is written — its screen too,
/// without waiting for it to print.
#[test]
fn turning_restore_on_writes_every_live_session_with_its_screen() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let temp = temp_dir("molf-r");
    write_daemon_json(&dirs_in(temp.path()), r#""sessions": { "restore": false }"#);
    let daemon = start_keeping(temp, &keys);
    let peer = connect(&daemon);
    let one = shell_with(&peer, "one", "idle");
    let two = shell_with(&peer, "two", "quiet");
    assert!(on_disk(&daemon).is_empty());
    peer.ok(Call::EditDaemonSettings {
        edits: vec![SettingEdit { path: vec!["sessions".into(), "restore".into()], value: Some(true.into()) }],
    });
    for session in [&one, &two] {
        let output = session_dir(&daemon, session.id).join("output.bin");
        assert!(until(|| output.is_file()), "{:?}: written without new output", session.id);
    }
    drop(peer);
    let daemon = start_keeping(stop(daemon), &keys);
    let peer = connect(&daemon);
    let mut screen = peer.attach(one.id);
    assert!(peer.wait_for_text(one.id, &mut screen, "idle-done"), "{}", text_of(&screen));
}

/// `sessions.keep_output: false`: records only, and the keyring is never
/// asked — not at the start, not on a reread.
#[test]
fn without_output_the_keyring_is_never_asked() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let temp = temp_dir("molf-r");
    write_daemon_json(&dirs_in(temp.path()), r#""sessions": { "keep_output": false }"#);
    let daemon = start_keeping(temp, &keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "plain", "z");
    assert!(until(|| session_dir(&daemon, session.id).join("record.json").is_file()));
    write_daemon_json(&daemon.dirs, r#""sessions": { "keep_output": false }, "name": "reread""#);
    assert!(until(|| matches!(peer.call(Call::Subscribe), CallResult::State(state) if state.name == "reread")));
    assert_eq!(keys.looks(), 0);
    assert!(!session_dir(&daemon, session.id).join("output.bin").exists());
}

/// A `SIGTERM` from a logout: the last output is written, and the sessions
/// are left as a crash leaves them. When their holders are gone too — the
/// reboot — the next daemon brings them back from disk, not from a holder:
/// the holders are dead before it starts, and the screen carries the mark
/// only a restore from disk puts there.
#[cfg(unix)]
#[test]
fn after_a_reboot_the_sessions_come_back_from_disk() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping_timed(temp_dir("molf-r"), &keys, Timing::default());
    let peer = connect(&daemon);
    let session = shell_with(&peer, "rebooted", "rebooting");
    drop(peer);
    let holders = holder_pids(&daemon);
    assert!(!holders.is_empty());
    daemon.hub.terminated();
    assert!(until(|| daemon.hub.has_left()));
    // What the reboot does to the holders.
    for pid in &holders {
        unsafe { libc::kill(*pid, libc::SIGKILL) };
    }
    assert!(until(|| holders.iter().all(|pid| !alive(*pid))), "the holders outlived the reboot");
    let daemon = start_keeping(daemon.into_temp(), &keys);
    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [session.id]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "rebooting-done"), "{}", text_of(&screen));
    assert!(matches!(restored_marks(&screen)[..], [(_, Some(_))]), "{:?}", screen.screen.marks);
}

/// A stop cut short by a crash leaves `stopping`, and the next daemon hangs
/// up every holder it finds (DM18 item 5) — their records stay, so the
/// sessions come back from disk, once each.
#[test]
fn a_stop_cut_short_comes_back_from_disk_once() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "cut", "short");
    assert!(until(|| session_dir(&daemon, session.id).join("output.bin").is_file()));
    drop(peer);
    std::fs::write(daemon.dirs.stopping(), b"").unwrap();
    let daemon = crash(daemon, &keys);
    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [session.id], "once");
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "short-done"), "{}", text_of(&screen));
    assert!(matches!(restored_marks(&screen)[..], [(_, Some(_))]), "from disk: {:?}", screen.screen.marks);
}

/// A session on disk older than the one a holder kept goes before it in
/// the list: the order is creation, not which way it came back.
#[test]
fn restored_and_taken_over_sessions_keep_their_order() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let living = shell_with(&peer, "living", "alive");
    drop(peer);
    let older = 0x5eed_u64;
    let dir = daemon.dirs.state.join("sessions").join(format!("{older:x}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("record.json"),
        format!(
            r#"{{"version":1,"id":{older},"name":"older","order":1,"cwd":"/tmp","cols":80,"rows":24,"written":1,
                "agent":{{"kind":null,"id":null,"resume":null}}}}"#
        ),
    )
    .unwrap();
    let daemon = crash(daemon, &keys);
    let after = sessions(&connect(&daemon));
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [SessionId(older), living.id]);
}

/// D330: a locked keyring is "attention" about Keep recent output with
/// Unlock… first; the unlock — here the stand-in's — takes it away, and the
/// key is then made, as the keyring said plainly there was none.
#[test]
fn a_locked_keyring_is_attention_until_it_is_unlocked() {
    let keys = Arc::new(MemoryKeys::new(Answer::Locked));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    assert!(until(|| !daemon.hub.conditions().is_empty()));
    let CallResult::State(state) = peer.call(Call::Subscribe) else { panic!("no state") };
    let [condition] = state.conditions.as_slice() else { panic!("{:?}", state.conditions) };
    assert_eq!(condition.kind, ConditionKind::HistoryKeyringLocked);
    assert_eq!(condition.need, Kind::Action);
    assert_eq!(
        condition.about.as_ref().map(|about| about.key.clone()),
        Some(vec!["sessions".into(), "keep_output".into()])
    );
    assert_eq!(condition.remedies[0], Remedy::UnlockKeyring);

    peer.ok(Call::UnlockKeyring);
    assert!(until(|| daemon.hub.conditions().is_empty()), "{:?}", daemon.hub.conditions());
    assert_eq!(keys.created(), 1);
}

/// The person closing the keyring's window is their answer: a code the
/// window says nothing for, and the condition stays.
#[test]
fn a_dismissed_unlock_is_a_code_not_a_sentence() {
    let keys = Arc::new(MemoryKeys::new(Answer::Locked));
    keys.unlock_ends(Err(molf_restore::UnlockError::Dismissed));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let error = peer.error(Call::UnlockKeyring);
    assert_eq!(error.keyring_failure(), Some(&KeyringFailure::Dismissed), "{error:?}");
    assert_eq!(error.message, None);
    assert!(until(|| daemon.hub.conditions().iter().any(|c| c.kind == ConditionKind::HistoryKeyringLocked)));
}

/// A keyring that does not answer within the start's wait is said to be
/// silent; its answer, when it comes, replaces that — the key it gives is
/// used from then on.
#[test]
fn a_silent_keyring_is_said_and_its_late_answer_taken() {
    let keys = Arc::new(MemoryKeys::new(Answer::Slow(Duration::from_secs(2), Box::new(Answer::Holds(key())))));
    let timing = Timing { keyring_wait: Duration::from_millis(200), ..quick() };
    let daemon = start_keeping_timed(temp_dir("molf-r"), &keys, timing);
    assert!(until(|| daemon.hub.conditions().iter().any(|c| c.kind == ConditionKind::HistoryKeyringSilent)));
    let peer = connect(&daemon);
    let session = shell_with(&peer, "late", "late");
    assert!(until(|| daemon.hub.conditions().is_empty()), "{:?}", daemon.hub.conditions());
    peer.type_line(&session, "echo again");
    assert!(until(|| session_dir(&daemon, session.id).join("output.bin").is_file()), "the late key writes");
}

/// Turn off in "Problems" is `sessions.keep_output: false`: the condition
/// goes, and so does the output on disk; the records stay.
#[test]
fn turning_output_off_takes_the_condition_and_the_output_away() {
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "out", "z");
    let dir = session_dir(&daemon, session.id);
    assert!(until(|| dir.join("output.bin").is_file()));
    keys.answer(Answer::Locked);
    write_daemon_json(&daemon.dirs, r#""name": "reread""#);
    assert!(until(|| !daemon.hub.conditions().is_empty()), "the locked keyring is said on a reread");

    peer.ok(Call::EditDaemonSettings {
        edits: vec![SettingEdit { path: vec!["sessions".into(), "keep_output".into()], value: Some(false.into()) }],
    });
    assert!(until(|| daemon.hub.conditions().is_empty()), "{:?}", daemon.hub.conditions());
    assert!(until(|| !dir.join("output.bin").exists()), "the output stayed");
    assert!(dir.join("record.json").is_file());
}

/// No keyring: a fact beside the setting only — `Info`, nothing in the
/// icon — with or without a desktop: nothing is lost yet (D337). A
/// window of this machine that says where its desktop is changes nothing.
#[test]
fn no_keyring_is_a_fact_with_a_desktop_or_without() {
    let keys = Arc::new(MemoryKeys::new(Answer::NoStore));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    assert!(until(|| !daemon.hub.conditions().is_empty()));
    let conditions = daemon.hub.conditions();
    let [condition] = conditions.as_slice() else { panic!("{conditions:?}") };
    assert_eq!((condition.kind.clone(), condition.need), (ConditionKind::HistoryNoKeyring, Kind::Note));
    assert!(condition.remedies.is_empty());

    let desktop = Some(vec![("WAYLAND_DISPLAY".to_string(), "wayland-9".to_string())]);
    let hello = ClientHello::new("test-window", Role::Window { desktop });
    let _window = peer(molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, hello).unwrap());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(daemon.hub.conditions(), conditions);
}

/// Sessions that cannot be written — their folder made read-only — are
/// "attention" about Restore sessions until a write passes again.
#[cfg(unix)]
#[test]
fn a_failing_write_is_said_until_one_passes() {
    use std::os::unix::fs::PermissionsExt;
    let keys = Arc::new(MemoryKeys::holding(key()));
    let daemon = start_keeping(temp_dir("molf-r"), &keys);
    let peer = connect(&daemon);
    let session = shell_with(&peer, "blocked", "w");
    let dir = session_dir(&daemon, session.id);
    assert!(until(|| dir.join("output.bin").is_file()));
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    peer.type_line(&session, "echo more");
    let not_written = |daemon: &Daemon| {
        daemon.hub.conditions().iter().any(|c| matches!(c.kind, ConditionKind::HistoryNotWritten { .. }))
    };
    assert!(until(|| not_written(&daemon)), "{:?}", daemon.hub.conditions());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    peer.type_line(&session, "echo again");
    assert!(until(|| !not_written(&daemon)), "{:?}", daemon.hub.conditions());
}

#[cfg(unix)]
fn holder_pids(daemon: &Daemon) -> Vec<i32> {
    let out = std::process::Command::new("pgrep").arg("-f").arg(daemon.dirs.holders()).output().expect("pgrep");
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|pid| pid.trim().parse().ok()).collect()
}

/// Still running: there, and not a zombie waiting for its parent.
#[cfg(unix)]
fn alive(pid: i32) -> bool {
    if unsafe { libc::kill(pid, 0) } != 0 {
        return false;
    }
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat.rsplit_once(')').is_none_or(|(_, rest)| !rest.trim_start().starts_with('Z')),
        Err(_) => true,
    }
}
