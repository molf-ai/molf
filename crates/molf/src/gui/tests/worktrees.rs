//! A new agent and git worktrees from the window (D315–D319): the keys,
//! the sheet, the first prompt held until the agent is up, "Remove
//! worktree…" and its undo — against the stand-in daemon, which makes and
//! removes worktrees by name. What git does is the daemon's own tests'.

use std::time::Duration;

use gpui_kit::AppContext as _;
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
    let agent = |state| Some(AgentInfo { background: 0, name: "claude".into(), state, what: None, seen: true });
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
    let agent = |state| Some(AgentInfo { background: 0, name: "claude".into(), state, what: None, seen: true });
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

const DAY: u64 = 86_400;

/// The worktree of `branch` at `/g/app-<branch>`, clean and pushed, last
/// touched `days` ago.
fn facts_of(branch: &str, days: u64) -> molf_proto::WorktreeFacts {
    let at = shell::facts::unix_now() - days * DAY;
    molf_proto::WorktreeFacts {
        path: WirePath::from(format!("/g/app-{branch}").as_str()),
        branch: Some(branch.into()),
        main: false,
        committed: Some(at),
        subject: Some(format!("Work on {branch}")),
        merged: false,
        upstream: None,
        unpushed: Some(0),
        changes: Some(0),
        sessions: 0,
        used: Some(at),
        locked: false,
        prunable: false,
    }
}

/// A project whose host lists `/g/app` and a worktree per branch of
/// `facts`, and says those facts of them.
fn with_worktrees(daemon: &Daemon, facts: Vec<molf_proto::WorktreeFacts>) {
    let mut listed = vec![molf_proto::Worktree {
        path: WirePath::from("/g/app"),
        branch: Some("main".into()),
        locked: false,
        prunable: false,
    }];
    listed.extend(facts.iter().map(|f| molf_proto::Worktree {
        path: f.path.clone(),
        branch: f.branch.clone(),
        locked: false,
        prunable: false,
    }));
    *daemon.0.worktrees.borrow_mut() = vec![molf_proto::RepoWorktrees {
        folder: WirePath::from("/g/app"),
        repo: WirePath::from("/g/app"),
        worktrees: listed,
    }];
    *daemon.0.worktree_facts.borrow_mut() = Some(molf_proto::RepoFacts {
        repo: WirePath::from("/g/app"),
        default: "origin/main".into(),
        remotes: true,
        worktrees: facts,
    });
}

fn facts_asked(daemon: &Daemon) -> Vec<Vec<String>> {
    calls(daemon)
        .into_iter()
        .filter_map(|call| match call {
            Call::WorktreeFacts { paths, .. } => Some(paths.iter().map(|p| p.display()).collect()),
            _ => None,
        })
        .collect()
}

/// D351, D353: the list asks the host what it knows of the worktrees once
/// with their listing, not again while that is fresh; a line under the
/// pointer shows it in a card, and asks for that worktree alone once what
/// is kept has aged.
#[gpui_kit::test]
fn a_worktree_s_card_says_what_its_host_knows(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let old = molf_proto::WorktreeFacts { unpushed: Some(2), ..facts_of("old", 30) };
    with_worktrees(&daemon, vec![old]);
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    assert_eq!(facts_asked(&daemon), [Vec::<String>::new()], "the whole repository, once, with its listing");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.ask_worktrees(None, true, cx)));
    cx.run_until_parked();
    assert_eq!(facts_asked(&daemon).len(), 1, "not again while fresh");

    let mut vcx = VisualTestContext::from_window(window, cx);
    let line = center(&mut vcx, "worktree-old");
    vcx.simulate_mouse_move(line, None, Modifiers::default());
    vcx.executor().advance_clock(Duration::from_secs(1));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("worktree-card").is_some(), "the card under the pointer");
    assert!(vcx.debug_bounds("worktree-card-subject").is_some(), "with its last commit");
    assert_eq!(facts_asked(&daemon).len(), 1, "what is kept is fresh");
    assert!(vcx.debug_bounds("worktree-card-chips").is_some(), "with its state as chips");
    let said = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        let facts = &shell.worktree_facts(crate::gui::table::LOCAL, std::path::Path::new("/g/app-old")).unwrap().facts;
        crate::gui::worktrees::card::facts_of(facts, true)
    });
    assert!(said.contains(&crate::gui::worktrees::card::Fact::Unpushed(2)), "{said:?}");

    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    vcx.executor().advance_clock(Duration::from_secs(120));
    vcx.run_until_parked();
    vcx.simulate_mouse_move(line, None, Modifiers::default());
    vcx.executor().advance_clock(Duration::from_secs(1));
    vcx.run_until_parked();
    assert_eq!(facts_asked(&daemon).last(), Some(&vec!["/g/app-old".to_string()]), "that one, after a while");
}

/// D352, D354: the head counts the worktrees old enough to clean up and
/// marks their lines; its sheet ticks the merged and the long idle ones,
/// shows the dirty one untickable and the unpushed one unticked; "Remove"
/// removes the ticked ones one after another without discarding anything,
/// skips one a session started in meanwhile, and the undo makes them again
/// with no terminal.
#[gpui_kit::test]
fn old_worktrees_are_counted_and_cleaned_up_together(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    with_worktrees(
        &daemon,
        vec![
            molf_proto::WorktreeFacts { merged: true, ..facts_of("done", 3) },
            facts_of("idle", 30),
            facts_of("late", 20),
            molf_proto::WorktreeFacts { changes: Some(2), ..facts_of("dirty", 30) },
            molf_proto::WorktreeFacts { unpushed: Some(1), ..facts_of("wip", 30) },
            facts_of("new", 1),
        ],
    );
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    assert!(has(cx, window, "project-stale-0"), "the head says some are old");
    let stale = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        let folder = shell.list_folders()[0].clone();
        shell.stale_paths(&folder, false).len()
    });
    assert_eq!(stale, 3, "merged, and the two idle ones");
    // Nobody works in any: one line until it is opened (D391).
    assert!(has(cx, window, "worktrees-idle-0") && !has(cx, window, "worktree-done"));
    press(cx, window, "worktrees-idle-0");
    assert!(has(cx, window, "worktree-stale-done") && !has(cx, window, "worktree-stale-new"));

    // The broom at rest is said; under the pointer the head's broom
    // button opens the sheet (D425).
    let mut vcx = VisualTestContext::from_window(window, cx);
    let head = center(&mut vcx, "project-0");
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    press(cx, window, "project-clean-0");
    assert!(dialog_open(cx, window) && has(cx, window, "worktree-cleanup"));
    for row in ["cleanup-done", "cleanup-idle", "cleanup-late", "cleanup-dirty", "cleanup-wip"] {
        assert!(has(cx, window, row), "{row}");
    }
    assert!(!has(cx, window, "cleanup-new"), "used yesterday");
    // Unticked: the idle one with every commit pushed can wait.
    press(cx, window, "cleanup-late");
    // A session starts in a ticked one while the sheet is open.
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let id = shell.model().windows()[0].id;
            shell.spawn_at(crate::gui::table::LOCAL, PathBuf::from("/g/app-idle"), Place::Window(id), cx)
        })
    });
    cx.run_until_parked();
    let spawned_before = spawned_in(&daemon).len();

    press(cx, window, "worktree-cleanup-confirm");
    let removed: Vec<(String, bool)> = calls(&daemon)
        .into_iter()
        .filter_map(|call| match call {
            Call::RemoveWorktree(remove) => Some((remove.path.display(), remove.discard)),
            _ => None,
        })
        .collect();
    assert_eq!(removed, [("/g/app-done".to_string(), false)], "the late one unticked, the idle one at work now");
    assert!(dialog_open(cx, window) && has(cx, window, "worktree-cleanup-refused"), "why one stayed");
    assert!(!has(cx, window, "worktree-done"), "its line went");
    assert!(has(cx, window, "worktree-cleanup-undo"));
    press(cx, window, "worktree-cleanup-close");
    assert!(!dialog_open(cx, window));

    press(cx, window, "worktree-cleanup-undo");
    let made: Vec<(String, Option<String>)> =
        created(&daemon).into_iter().map(|new| (new.branch, new.path.map(|p| p.display()))).collect();
    assert_eq!(made, [("done".to_string(), Some("/g/app-done".to_string()))]);
    assert_eq!(spawned_in(&daemon).len(), spawned_before, "no terminal for the undo");
}

/// D352: `sidebar.stale_days` 0 asks nothing ahead and counts nothing.
#[gpui_kit::test]
fn no_days_no_count_and_nothing_asked_ahead(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    with_worktrees(&daemon, vec![molf_proto::WorktreeFacts { merged: true, ..facts_of("done", 3) }]);
    let settings = r#"{
      "sidebar": { "stale_days": 0 },
      "projects": [ { "name": "app", "path": "/g/app" } ]
    }"#;
    let window = start_in_project(cx, daemon.clone(), settings);
    assert!(facts_asked(&daemon).is_empty());
    assert!(!has(cx, window, "project-stale-0"));
}

/// A held reply models a removal committed by the host but not yet
/// acknowledged in the window. Release it without borrowing across the
/// callback, which may immediately enqueue the next reply.
fn answer_removal(daemon: &Daemon, cx: &mut TestAppContext) {
    let reply = daemon.0.removal_replies.borrow_mut().pop_front().expect("a removal in flight");
    reply();
    cx.run_until_parked();
}

#[derive(Clone, Copy)]
enum CloseCleanup {
    Cancel,
    Escape,
    Outside,
    Replace,
}

/// D427: one acknowledged removal, one still in flight, one not begun.
/// Every closing path preserves the completed work and its Undo, stops
/// the queue, and leaves a replacement dialog alone.
fn close_cleanup_midway(cx: &mut TestAppContext, close: CloseCleanup) {
    let daemon = Daemon::default();
    daemon.0.hold_removals.set(true);
    with_worktrees(
        &daemon,
        vec![
            molf_proto::WorktreeFacts { merged: true, ..facts_of("done", 3) },
            facts_of("idle", 30),
            facts_of("later", 30),
        ],
    );
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    cx.update_window(window, |_, window, cx| {
        crate::gui::worktrees::cleanup::open(crate::gui::table::LOCAL, PathBuf::from("/g/app"), false, window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    let before = VisualTestContext::from_window(window, cx).debug_bounds("worktree-cleanup-confirm").unwrap();
    press(cx, window, "worktree-cleanup-confirm");
    assert!(has(cx, window, "worktree-cleanup-progress"));
    assert_eq!(
        VisualTestContext::from_window(window, cx).debug_bounds("worktree-cleanup-confirm"),
        Some(before),
        "progress must not move or resize the button"
    );
    answer_removal(&daemon, cx);
    match close {
        CloseCleanup::Cancel => press(cx, window, "worktree-cleanup-cancel"),
        CloseCleanup::Escape => cx.simulate_keystrokes(window, "escape"),
        CloseCleanup::Outside => {
            // The title bar deliberately does not dismiss dialogs.
            VisualTestContext::from_window(window, cx).simulate_click(point(px(10.), px(100.)), Modifiers::default());
        }
        CloseCleanup::Replace => {
            cx.update_window(window, |_, window, cx| {
                use gpui_kit::component::WindowExt as _;
                window.close_dialog(cx);
                // Before a new frame releases the old sheet's rendered view.
                crate::gui::worktrees::cleanup::open(
                    crate::gui::table::LOCAL,
                    PathBuf::from("/g/app"),
                    false,
                    window,
                    cx,
                );
                let reply = daemon.0.removal_replies.borrow_mut().pop_front().unwrap();
                reply();
            })
            .unwrap();
        }
    }
    if !matches!(close, CloseCleanup::Replace) {
        answer_removal(&daemon, cx);
    }
    cx.run_until_parked();
    let removed: Vec<String> = calls(&daemon)
        .into_iter()
        .filter_map(|call| match call {
            Call::RemoveWorktree(remove) => Some(remove.path.display()),
            _ => None,
        })
        .collect();
    assert_eq!(removed, ["/g/app-done", "/g/app-idle"], "the in-flight one finishes; the rest never start");
    assert_eq!(dialog_open(cx, window), matches!(close, CloseCleanup::Replace), "only the replacement stays open");
    assert!(!has(cx, window, "worktree-done") && !has(cx, window, "worktree-idle"), "removed lines went");
    assert!(has(cx, window, "worktree-later"), "the last was not begun");
    assert!(has(cx, window, "worktree-cleanup-undo"), "Undo survives the sheet");
    if matches!(close, CloseCleanup::Replace) {
        press(cx, window, "worktree-cleanup-cancel");
    }
    press(cx, window, "worktree-cleanup-undo");
    let restored: Vec<String> = created(&daemon).into_iter().map(|new| new.path.unwrap().display()).collect();
    assert_eq!(restored, ["/g/app-done", "/g/app-idle"], "all and only the successful removals are restored");
    assert_eq!(spawned_in(&daemon).len(), 1, "Undo starts no terminals");
}

#[gpui_kit::test]
fn a_clean_up_closed_midway_still_offers_its_undo(cx: &mut TestAppContext) {
    close_cleanup_midway(cx, CloseCleanup::Cancel);
}

#[gpui_kit::test]
fn escaping_a_clean_up_midway_still_offers_its_undo(cx: &mut TestAppContext) {
    close_cleanup_midway(cx, CloseCleanup::Escape);
}

#[gpui_kit::test]
fn clicking_outside_a_clean_up_midway_still_offers_its_undo(cx: &mut TestAppContext) {
    close_cleanup_midway(cx, CloseCleanup::Outside);
}

#[gpui_kit::test]
fn a_finished_clean_up_does_not_close_its_replacement(cx: &mut TestAppContext) {
    close_cleanup_midway(cx, CloseCleanup::Replace);
}

/// D426: while a head's menu is open its card does not come up over it,
/// however long the pointer stays; once the menu is gone it does again.
#[gpui_kit::test]
fn a_head_s_card_waits_while_its_menu_is_open(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    with_worktrees(&daemon, vec![facts_of("old", 30)]);
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let head = center(&mut vcx, "project-0");
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("worktree-card").is_some(), "the card was already visible before the menu");
    vcx.simulate_mouse_down(head, MouseButton::Right, Modifiers::default());
    vcx.simulate_mouse_up(head, MouseButton::Right, Modifiers::default());
    vcx.run_until_parked();
    let left = point(head.x - px(30.), head.y);
    vcx.simulate_mouse_move(left, None, Modifiers::default());
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("worktree-card").is_none(), "no card over the menu");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    vcx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    vcx.run_until_parked();
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("worktree-card").is_some(), "the card again, the menu gone");
}

/// D460, D426: a right click on a head's "+" with nothing to tick — no
/// agent line, no program, no DeepSeek — is the head's own menu, as before
/// the chooser, not an empty one that is never drawn: once it is gone the
/// card comes up again.
#[gpui_kit::test]
fn a_plus_with_nothing_to_tick_leaves_its_right_click_to_the_head(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    with_worktrees(&daemon, vec![facts_of("old", 30)]);
    let settings = r#"{ "agent": { "command": "", "codex_command": "" },
                       "projects": [ { "name": "app", "path": "/g/app" } ] }"#;
    let window = start_in_project(cx, daemon.clone(), settings);
    let right_click_plus = |cx: &mut TestAppContext| {
        let mut vcx = VisualTestContext::from_window(window, cx);
        vcx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
        let head = center(&mut vcx, "project-0");
        vcx.simulate_mouse_move(head, None, Modifiers::default());
        vcx.run_until_parked();
        let plus = center(&mut vcx, "project-new-0");
        vcx.simulate_mouse_move(plus, None, Modifiers::default());
        vcx.simulate_mouse_down(plus, MouseButton::Right, Modifiers::default());
        vcx.simulate_mouse_up(plus, MouseButton::Right, Modifiers::default());
        vcx.run_until_parked();
    };
    right_click_plus(cx);
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    vcx.run_until_parked();
    let head = center(&mut vcx, "project-0");
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("worktree-card").is_some(), "the list's tooltips not held by a menu never drawn");

    right_click_plus(cx);
    // The head's menu ends in its clean-up (D354).
    cx.simulate_keystrokes(window, "up enter");
    cx.run_until_parked();
    assert!(dialog_open(cx, window) && has(cx, window, "worktree-cleanup"), "the head's own menu");
    assert_eq!(spawned_in(&daemon).len(), 1, "nothing started");
}

/// At the reviewer's 190–200 pt width the head has room for its name,
/// and its stale hint retains real bounds beside the session count.
#[gpui_kit::test]
fn a_narrow_head_keeps_its_name_and_stale_hint(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    with_worktrees(&daemon, vec![facts_of("old", 30)]);
    let settings = SETTINGS.replace("\"name\": \"app\"", "\"name\": \"golove-frontend\"");
    let window = start_in_project(cx, daemon, &settings);
    cx.simulate_window_resize(window, gpui_kit::size(px(900.), px(700.)));
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let head = vcx.debug_bounds("project-0").unwrap();
    let name = vcx.debug_bounds("project-name-0").unwrap();
    let hint = vcx.debug_bounds("project-stale-0").unwrap();
    assert!(head.size.width >= px(180.) && head.size.width <= px(200.), "{head:?}");
    assert!(name.size.width >= px(100.), "a full project name, not an unused action slot: {name:?}");
    assert!(hint.size.width >= px(18.) && hint.right() <= head.right(), "a visible hint: {hint:?}");
    vcx.simulate_mouse_move(head.center(), None, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(vcx.debug_bounds("project-name-0"), Some(name), "hover moves no text");
    assert!(vcx.debug_bounds("project-clean-0").is_some(), "the broom opens clean-up on hover");
}

/// A long base branch must not truncate the reason or push it outside
/// the sheet; blocked checkboxes must stay unticked when pressed.
#[gpui_kit::test]
fn cleanup_reasons_wrap_and_blocked_worktrees_cannot_be_ticked(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    with_worktrees(
        &daemon,
        vec![
            molf_proto::WorktreeFacts { merged: true, ..facts_of("done", 3) },
            molf_proto::WorktreeFacts { changes: Some(3), ..facts_of("dirty", 30) },
        ],
    );
    daemon.0.worktree_facts.borrow_mut().as_mut().unwrap().default =
        "origin/a-long-default-branch-with-enough-words-to-need-more-than-one-line".into();
    let window = start_in_project(cx, daemon.clone(), SETTINGS);
    cx.update_window(window, |_, window, cx| {
        crate::gui::worktrees::cleanup::open(crate::gui::table::LOCAL, PathBuf::from("/g/app"), false, window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window, cx);
    let body = vcx.debug_bounds("worktree-cleanup").unwrap();
    let reason = vcx.debug_bounds("cleanup-reason").unwrap();
    assert!(reason.size.height > px(18.), "the whole reason wraps: {reason:?}");
    assert!(reason.right() <= body.right() && reason.left() >= body.left(), "inside the sheet: {reason:?}");
    press(cx, window, "cleanup-dirty");
    press(cx, window, "worktree-cleanup-confirm");
    let removed: Vec<String> = calls(&daemon)
        .into_iter()
        .filter_map(|call| match call {
            Call::RemoveWorktree(remove) => Some(remove.path.display()),
            _ => None,
        })
        .collect();
    assert_eq!(removed, ["/g/app-done"], "uncommitted work is never selected by clean-up");
}
