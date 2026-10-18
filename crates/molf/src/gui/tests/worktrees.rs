//! A new agent and git worktrees from the window (D315–D319): the keys,
//! the sheet, the first prompt held until the agent is up, "Remove
//! worktree…" and its undo — against the stand-in daemon, which makes and
//! removes worktrees by name. What git does is the daemon's own tests'.

use std::time::Duration;

use molf_proto::{AgentInfo, AgentState, NewWorktree, Repo, WirePath, WorktreeBases, WorktreeState};

use super::*;

const SETTINGS: &str = r#"{
  "agent": { "command": "claude --dangerously-skip-permissions" },
  "projects": [ { "name": "app", "path": "/g/app" } ]
}"#;

fn repo(worktree: &str, branch: &str) -> Option<Box<Repo>> {
    Some(Box::new(Repo {
        root: WirePath::from("/g/app"),
        worktree: WirePath::from(worktree),
        branch: Some(branch.to_string()),
    }))
}

/// A window with one terminal, working in `/g/app/src` of the project.
fn start_in_project(cx: &mut TestAppContext, daemon: Daemon, settings: &str) -> AnyWindowHandle {
    launch_with_settings(cx, daemon, Some(settings));
    change(cx, 1, |info| {
        info.cwd = WirePath::from("/g/app/src");
        info.repo = repo("/g/app", "main");
    });
    cx.windows()[0]
}

fn bases() -> WorktreeBases {
    WorktreeBases {
        repo: WirePath::from("/g/app"),
        default: "origin/main".into(),
        branches: vec!["origin/main".into(), "main".into(), "feat-old".into()],
        setup: Some("orca.yaml".into()),
        env_files: vec![".env".into()],
    }
}

fn calls(daemon: &Daemon) -> Vec<Call> {
    daemon.0.calls.borrow().clone()
}

fn spawned_in(daemon: &Daemon) -> Vec<String> {
    calls(daemon)
        .into_iter()
        .filter_map(|call| match call {
            Call::Spawn(spawn) => Some(spawn.cwd.display()),
            _ => None,
        })
        .collect()
}

fn submitted(daemon: &Daemon) -> Vec<(u64, String)> {
    calls(daemon)
        .into_iter()
        .filter_map(|call| match call {
            Call::Submit { session, text, .. } => Some((session.0, text)),
            _ => None,
        })
        .collect()
}

fn created(daemon: &Daemon) -> Vec<NewWorktree> {
    calls(daemon)
        .into_iter()
        .filter_map(|call| match call {
            Call::CreateWorktree(new) => Some(new),
            _ => None,
        })
        .collect()
}

/// D318: the new-agent key opens a terminal at the top of the worktree the
/// session in front works in, and the daemon types `agent.command` into
/// its shell, flags and all.
#[gpui_kit::test]
fn the_agent_key_starts_the_agent_command_where_the_work_is(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    change(cx, 1, |info| {
        info.cwd = WirePath::from("/g/app-fix/src/deep");
        info.repo = repo("/g/app-fix", "fix");
    });
    cx.simulate_keystrokes(window, "ctrl-alt-t");
    cx.run_until_parked();
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/app-fix"), "the worktree's top");
    assert_eq!(submitted(&daemon), [(2, "claude --dangerously-skip-permissions".to_string())]);
    let front = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        shell.model().selected_session(shell.model().windows()[0].id)
    });
    assert_eq!(front.map(|s| s.id), Some(2), "shown where the person is");
}

/// D318: an empty `agent.command` opens a plain terminal, and the empty
/// island offers the agent and the worktree first.
#[gpui_kit::test]
fn the_empty_island_offers_the_agent_and_the_worktree(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    pin(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    cx.run_until_parked();
    for selector in ["island-empty", "empty-new-agent", "empty-new-worktree", "empty-new-terminal"] {
        assert!(has(cx, window, selector), "{selector}");
    }
    press(cx, window, "empty-new-agent");
    assert_eq!(submitted(&daemon).last().map(|(_, text)| text.as_str()), Some("claude --dangerously-skip-permissions"));

    let empty = molf_settings::Edit::set(&["agent", "command"], "");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.edit_settings(vec![empty], cx)));
    cx.run_until_parked();
    assert!(cx.update(|cx| shell::shell(cx).read(cx).agent_command().is_none()));
    let before = submitted(&daemon).len();
    cx.simulate_keystrokes(window, "ctrl-alt-t");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon).len(), before, "a terminal, nothing typed");
}

/// D315: the sheet makes the worktree on the host from the project in
/// front — the task's name as the branch, the remote's default branch as
/// the base, the env files and the setup — then opens its terminal with
/// the setup and the agent typed, and gives the agent its first prompt
/// once it is up.
#[gpui_kit::test]
fn a_worktree_is_made_from_the_sheet_with_its_agent_and_first_prompt(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.bases.borrow_mut() = Some(bases());
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    cx.simulate_keystrokes(window, "ctrl-alt-n");
    cx.run_until_parked();
    assert!(dialog_open(cx, window));
    assert!(has(cx, window, "worktree-sheet"));
    let asked = calls(&daemon)
        .into_iter()
        .any(|call| matches!(call, Call::WorktreeBases { folder } if folder.display() == "/g/app"));
    assert!(asked, "the project of the session in front");
    for selector in ["worktree-copy-env", "worktree-setup", "worktree-agent", "worktree-prompt"] {
        assert!(has(cx, window, selector), "{selector}");
    }

    cx.simulate_input(window, "Fix feed sound");
    assert!(has(cx, window, "worktree-preview"));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let prompt = center(&mut vcx, "worktree-prompt");
    vcx.simulate_click(prompt, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_input(window, "make it louder");
    press(cx, window, "worktree-create");

    let made = created(&daemon);
    assert_eq!(made.len(), 1);
    assert_eq!((made[0].repo.display(), made[0].branch.as_str()), ("/g/app".into(), "fix-feed-sound"));
    assert_eq!(made[0].base.as_deref(), Some("origin/main"), "the remote's default branch");
    assert!(made[0].fetch && made[0].copy_env && made[0].setup && made[0].path.is_none());
    assert!(!dialog_open(cx, window), "done, the sheet goes");
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/app-fix-feed-sound"));
    assert_eq!(
        submitted(&daemon),
        [(2, "bash '/g/app/.git/worktrees/x/flof-setup.sh' && claude --dangerously-skip-permissions".to_string())],
        "the setup, and the agent after it; the prompt waits"
    );
    let session = SessionId::new(0, 2);
    assert!(cx.update(|cx| shell::shell(cx).read(cx).prompt_waits(session)));

    // The daemon says where it is (S12): under the project, on a line of
    // its own.
    change(cx, 2, |info| info.repo = repo("/g/app-fix-feed-sound", "fix-feed-sound"));
    assert!(has(cx, window, "worktree-fix-feed-sound"), "the new worktree under its project");

    // The agent comes up: after a moment's settle, the prompt goes in once.
    let agent = |state| Some(AgentInfo { name: "claude".into(), state, what: None, seen: true });
    change(cx, 2, |info| info.agent = agent(AgentState::Present));
    assert_eq!(submitted(&daemon).len(), 1, "not at once");
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(submitted(&daemon).last(), Some(&(2, "make it louder".to_string())));
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).prompt_waits(session)));
    change(cx, 2, |info| info.agent = agent(AgentState::Done));
    change(cx, 2, |info| info.agent = agent(AgentState::Present));
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(submitted(&daemon).len(), 2, "once");
}

/// D315: a person who types into the new agent first has taken over: the
/// first prompt is given up rather than sent after their turn.
#[gpui_kit::test]
fn a_first_prompt_is_given_up_when_the_person_types_first(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.bases.borrow_mut() = Some(WorktreeBases { setup: None, ..bases() });
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    cx.simulate_keystrokes(window, "ctrl-alt-n");
    cx.run_until_parked();
    cx.simulate_input(window, "quick");
    let mut vcx = VisualTestContext::from_window(window, cx);
    let prompt = center(&mut vcx, "worktree-prompt");
    vcx.simulate_click(prompt, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_input(window, "first");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), [(2, "claude --dangerously-skip-permissions".to_string())], "no setup to run");
    let agent = |state| Some(AgentInfo { name: "claude".into(), state, what: None, seen: true });
    change(cx, 2, |info| info.agent = agent(AgentState::Present));
    change(cx, 2, |info| info.agent = agent(AgentState::Working));
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    change(cx, 2, |info| info.agent = agent(AgentState::Done));
    change(cx, 2, |info| info.agent = agent(AgentState::Present));
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(submitted(&daemon).len(), 1, "never sent");
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).prompt_waits(SessionId::new(0, 2))));
}

/// D315: what the host refuses is said in the sheet, which stays; a
/// folder in no repository is said before anything is asked.
#[gpui_kit::test]
fn a_refusal_is_said_in_the_sheet(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.bases.borrow_mut() = Some(bases());
    let exists = molf_proto::WorktreeFailure::Exists { path: WirePath::from("/g/app-fix") };
    *daemon.0.refuse_worktree.borrow_mut() = Some(exists);
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    cx.simulate_keystrokes(window, "ctrl-alt-n");
    cx.run_until_parked();
    cx.simulate_input(window, "fix");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(created(&daemon).len(), 1);
    assert!(dialog_open(cx, window) && has(cx, window, "worktree-error"), "said where it was asked");
    assert_eq!(spawned_in(&daemon).len(), 1, "no terminal");

    *daemon.0.bases.borrow_mut() = None;
    VisualTestContext::from_window(window, cx).update(|window, cx| {
        use gpui_kit::component::WindowExt as _;
        window.close_dialog(cx)
    });
    cx.simulate_keystrokes(window, "ctrl-alt-n");
    cx.run_until_parked();
    assert!(has(cx, window, "worktree-refused"), "not a repository");
    cx.simulate_input(window, "x");
    press(cx, window, "worktree-create");
    assert_eq!(created(&daemon).len(), 1, "nothing asked of a folder in no repository");
}

/// D317: "Remove worktree…" says what goes, asks for "discard" before
/// changes go, and the removal stops the worktree's sessions; the undo
/// makes it again from its commit, with a terminal in it.
#[gpui_kit::test]
fn a_worktree_is_removed_after_saying_what_goes_and_comes_back_with_the_undo(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let id = shell.model().windows()[0].id;
            shell.spawn_at(crate::gui::table::LOCAL, PathBuf::from("/g/app-fix"), Place::Window(id), cx)
        })
    });
    cx.run_until_parked();
    change(cx, 2, |info| info.repo = repo("/g/app-fix", "fix"));
    assert!(has(cx, window, "worktree-fix"));
    *daemon.0.worktree_state.borrow_mut() = Some(WorktreeState {
        path: WirePath::from("/g/app-fix"),
        repo: WirePath::from("/g/app"),
        branch: Some("fix".into()),
        head: "abc123".into(),
        changes: 2,
        unpushed: Some(1),
        merged: false,
        sessions: vec![molf_proto::SessionId(2)],
        main: false,
    });

    VisualTestContext::from_window(window, cx).update(|window, cx| {
        crate::gui::worktrees::remove::open(crate::gui::table::LOCAL, PathBuf::from("/g/app-fix"), window, cx)
    });
    cx.run_until_parked();
    assert!(has(cx, window, "worktree-remove-facts"));
    press(cx, window, "worktree-remove-confirm");
    let removals = || calls(&daemon).into_iter().filter(|c| matches!(c, Call::RemoveWorktree(_))).count();
    assert_eq!(removals(), 0, "changes are not discarded without the tick");

    press(cx, window, "worktree-discard");
    press(cx, window, "worktree-remove-confirm");
    let asked = calls(&daemon).into_iter().find_map(|call| match call {
        Call::RemoveWorktree(remove) => Some(remove),
        _ => None,
    });
    assert_eq!(asked.map(|r| (r.path.display(), r.discard)), Some(("/g/app-fix".into(), true)));
    assert!(!dialog_open(cx, window));
    assert_eq!(sessions(cx), [1], "its session stopped");
    assert!(!has(cx, window, "worktree-fix"));

    press(cx, window, "worktree-undo");
    let undo = created(&daemon).pop().expect("made again");
    assert_eq!((undo.branch.as_str(), undo.base.as_deref()), ("fix", Some("abc123")));
    assert_eq!(undo.path.map(|p| p.display()).as_deref(), Some("/g/app-fix"), "where it was");
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/app-fix"), "a terminal in it again");
}

/// D317: the undo is offered for ten seconds, then the toast goes.
#[gpui_kit::test]
fn the_undo_goes_after_ten_seconds(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    *daemon.0.worktree_state.borrow_mut() = Some(WorktreeState {
        path: WirePath::from("/g/app-done"),
        repo: WirePath::from("/g/app"),
        branch: Some("done".into()),
        head: "def456".into(),
        changes: 0,
        unpushed: Some(0),
        merged: true,
        sessions: Vec::new(),
        main: false,
    });
    VisualTestContext::from_window(window, cx).update(|window, cx| {
        crate::gui::worktrees::remove::open(crate::gui::table::LOCAL, PathBuf::from("/g/app-done"), window, cx)
    });
    cx.run_until_parked();
    press(cx, window, "worktree-remove-confirm");
    assert!(has(cx, window, "worktree-undo"));
    cx.executor().advance_clock(Duration::from_secs(11));
    cx.run_until_parked();
    assert!(!has(cx, window, "worktree-undo"), "gone");
}

/// D332: every worktree the host lists shows under its project with its
/// branch — those sessions work in first, the idle ones after them,
/// muted — and a click on an idle one starts the agent there. Claude
/// Code's own stays out while nobody works in it; asked again when the
/// window comes back, a worktree made meanwhile shows.
#[gpui_kit::test]
fn every_worktree_of_a_project_is_listed_and_an_idle_one_starts_an_agent(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let worktree = |path: &str, branch: &str| molf_proto::Worktree {
        path: WirePath::from(path),
        branch: Some(branch.into()),
        locked: false,
        prunable: false,
    };
    *daemon.0.worktrees.borrow_mut() = vec![molf_proto::RepoWorktrees {
        folder: WirePath::from("/g/app"),
        repo: WirePath::from("/g/app"),
        worktrees: vec![
            worktree("/g/app", "main"),
            worktree("/g/app-feed", "feed"),
            worktree("/g/app-fix", "fix"),
            worktree("/g/app/.claude/worktrees/wf_1", "wf_1"),
        ],
    }];
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    change(cx, 1, |info| {
        info.cwd = WirePath::from("/g/app-fix/src");
        info.repo = repo("/g/app-fix", "fix");
    });
    assert!(has(cx, window, "worktree-fix") && has(cx, window, "worktree-feed"));
    assert!(!has(cx, window, "worktree-wf_1"), "Claude Code's own, idle");
    assert!(!has(cx, window, "worktree-main"), "the main checkout is the project's own");
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (fix, feed) = (center(&mut vcx, "worktree-fix"), center(&mut vcx, "worktree-feed"));
    assert!(fix.y < feed.y, "the one sessions work in first");

    press(cx, window, "worktree-feed");
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/app-feed"));
    assert_eq!(submitted(&daemon).last().map(|(_, text)| text.as_str()), Some("claude --dangerously-skip-permissions"));

    daemon.0.worktrees.borrow_mut()[0].worktrees.push(worktree("/g/app-late", "late"));
    // What a window coming back asks (`worktrees_on_return`, which the
    // test's activation may have just used up).
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.ask_worktrees(None, true, cx)));
    cx.run_until_parked();
    // Two idle ones now: folded into one line (D391), shown by a click.
    assert!(has(cx, window, "worktrees-idle-0") && !has(cx, window, "worktree-late"));
    press(cx, window, "worktrees-idle-0");
    assert!(has(cx, window, "worktree-late"), "made by hand meanwhile, found on the way back");
}
