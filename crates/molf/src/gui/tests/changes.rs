//! The Changes panel (D300): what the window asks its daemons to watch and
//! when, and what a watched repository's news becomes.

use molf_proto::{GitChange, GitFile, GitState, GitStatus};

use super::*;
use crate::gui::{changes, table::LOCAL};

/// Every `GitWatch` the stand-in heard, as session numbers: all of them,
/// and those in front.
fn watches(daemon: &Daemon) -> Vec<(Vec<u64>, Vec<u64>)> {
    let ids = |list: &[molf_proto::SessionId]| list.iter().map(|s| s.0).collect::<Vec<_>>();
    daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::GitWatch { sessions, focused } => Some((ids(sessions), ids(focused))),
            _ => None,
        })
        .collect()
}

fn state(cx: &mut TestAppContext, session: u64) -> Option<GitState> {
    cx.update(|cx| changes::state(SessionId::new(LOCAL, session), cx).cloned())
}

fn told(cx: &mut TestAppContext, session: u64, state: GitState) {
    let update = Update::GitStatus { session: molf_proto::SessionId(session), state };
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(LOCAL, update, cx)));
    cx.run_until_parked();
}

fn dirty() -> GitState {
    GitState::Repository(GitStatus {
        branch: Some("feature".into()),
        files: vec![GitFile {
            path: "src/a.rs".into(),
            unstaged: Some(GitChange::Modified),
            lines: Some((3, 1)),
            ..GitFile::default()
        }],
        ..GitStatus::default()
    })
}

#[gpui_kit::test]
fn nothing_is_watched_until_the_panel_opens_and_nothing_after_it_closes(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 2, daemon.clone());
    told(cx, 2, dirty());
    assert!(watches(&daemon).is_empty(), "no panel, no watch");
    assert_eq!(state(cx, 2), None, "news nobody asked for is dropped");

    cx.simulate_keystrokes(window, "ctrl-shift-g");
    cx.run_until_parked();
    assert!(has(cx, window, "changes-panel"));
    assert_eq!(
        watches(&daemon),
        vec![(vec![1, 2], vec![2])],
        "the session in front closely, every one for its badge, in one call"
    );
    told(cx, 2, dirty());
    assert_eq!(state(cx, 2), Some(dirty()));

    // The tab in front changes: so does the watch, once.
    cx.simulate_keystrokes(window, "alt-1");
    cx.run_until_parked();
    assert_eq!(watches(&daemon).last(), Some(&(vec![1, 2], vec![1])));
    assert_eq!(watches(&daemon).len(), 2);

    cx.simulate_keystrokes(window, "ctrl-shift-g");
    cx.run_until_parked();
    assert!(!has(cx, window, "changes-panel"));
    assert_eq!(watches(&daemon).last(), Some(&(vec![], vec![])), "closed: the daemon stops looking");
    assert_eq!(state(cx, 2), None, "and what it said is forgotten");
}

#[gpui_kit::test]
fn a_new_session_joins_the_watch(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    cx.simulate_keystrokes(window, "ctrl-shift-g");
    cx.run_until_parked();
    assert_eq!(watches(&daemon), vec![(vec![1], vec![1])]);
    cx.simulate_keystrokes(window, "ctrl-shift-t");
    cx.run_until_parked();
    assert_eq!(watches(&daemon).last(), Some(&(vec![1, 2], vec![2])));
}
