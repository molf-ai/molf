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

/// A tab's name keeps its first eight characters whatever stands beside it
/// (live check: "+35649 −362" and the host's name left "golove-frontend"
/// as "g…"): the badge is short, and cut before the name is.
#[gpui_kit::test]
fn a_badge_never_takes_a_tab_s_name(cx: &mut TestAppContext) {
    let (devbox, window) = with_devbox(cx);
    let id = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].id);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.spawn_at(devbox, PathBuf::from("/srv"), Place::Window(id), cx))
    });
    cx.run_until_parked();
    change(cx, 1, |info| info.name = "golove-frontend".into());
    let tab = model(cx).tab_of(SessionId::new(LOCAL, 1)).expect("a tab");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| drop(shell.apply(cx, |ws| ws.select(tab)))));
    cx.simulate_keystrokes(window, "ctrl-shift-g");
    cx.run_until_parked();
    let huge = GitState::Repository(GitStatus {
        files: vec![GitFile {
            path: "package-lock.json".into(),
            unstaged: Some(GitChange::Modified),
            lines: Some((35649, 362)),
            ..GitFile::default()
        }],
        ..GitStatus::default()
    });
    told(cx, 1, huge);
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let bounds = |vcx: &mut VisualTestContext, selector: String| {
        vcx.debug_bounds(leak(selector.clone())).unwrap_or_else(|| panic!("no {selector}"))
    };
    let name = bounds(&mut vcx, format!("tab-name-{}", tab.0));
    let badge = bounds(&mut vcx, "changes-badge-0-1".to_string());
    let close = bounds(&mut vcx, format!("close-{}", tab.0));
    let whole = bounds(&mut vcx, format!("tab-{}", tab.0));
    let floor = vcx.update(|window, _| crate::gui::look::name_floor("golove-frontend").to_pixels(window.rem_size()));
    assert!(name.size.width >= floor, "the name keeps its floor: {name:?} {floor:?}");
    assert!(
        badge.right() <= close.left() && close.right() <= whole.right(),
        "nothing pushed out: name {name:?} badge {badge:?} close {close:?} tab {whole:?}"
    );
}

#[test]
fn a_badge_says_large_counts_short_and_never_more() {
    assert_eq!(changes::added_short(999), "+999");
    assert_eq!(changes::added_short(1_999), "+1.9k");
    assert_eq!(changes::added_short(2_000), "+2k");
    assert_eq!(changes::added_short(35_649), "+35k");
    assert_eq!(changes::removed_short(362), "−362");
    assert_eq!(changes::removed_short(1_250_000), "−1.2M");
    assert_eq!(changes::removed_short(48_000_000), "−48M");
}

/// Every answer reaches the panel inside the shell's update — the link's
/// news is taken in there — and taking a diff in reads the shell for the
/// host's name: done after the shell lets go, or the second lease aborts
/// the window (seen live on the first click on a file).
#[gpui_kit::test]
fn a_diff_s_answer_is_taken_in_after_the_shell_lets_go(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    cx.simulate_keystrokes(window, "ctrl-shift-g");
    cx.run_until_parked();
    told(cx, 1, dirty());
    press(cx, window, "changes-file-0");
    let asked =
        daemon.0.calls.borrow().iter().any(|call| matches!(call, Call::GitDiff { path, .. } if path == "src/a.rs"));
    assert!(asked, "the diff asked of the session's host");
    assert!(has(cx, window, "changes-panel"), "and its answer taken in");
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

/// D436: on a small screen the panel gives way to the terminal — at most
/// 60% of the island, which is narrower than the window — and what it holds
/// stays inside it: the buttons go onto a line of their own, a long remote
/// branch is cut.
#[gpui_kit::test]
fn a_small_window_keeps_the_panel_and_what_it_holds_inside(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let width = 560.;
    cx.simulate_window_resize(window, gpui_kit::size(px(width), px(700.)));
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "ctrl-shift-g");
    cx.run_until_parked();
    let GitState::Repository(mut status) = dirty() else { unreachable!() };
    status.upstream = Some("origin/a-remote-branch-with-a-name-far-too-long-for-a-narrow-panel".into());
    status.remote = true;
    status.ahead = 12;
    told(cx, 2, GitState::Repository(status));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let panel = vcx.debug_bounds("changes-panel").expect("the panel is open");
    let island = vcx.debug_bounds("island").expect("the island");
    assert!(panel.size.width <= px(width * 0.6), "it gives way: {panel:?} in a {width} window");
    // In sight: the groups beside it shrink, they do not push it out (the
    // owner's screen showed the panel open and nothing of it).
    assert!(
        panel.left() >= island.left() && panel.right() <= island.right(),
        "the panel {panel:?} inside the island {island:?}"
    );
    for part in ["changes-upstream", "changes-commit", "changes-commit-push"] {
        let bounds = vcx.debug_bounds(part).unwrap_or_else(|| panic!("{part} is drawn"));
        assert!(
            bounds.left() >= panel.left() && bounds.right() <= panel.right(),
            "{part} {bounds:?} inside the panel {panel:?}"
        );
    }
}
