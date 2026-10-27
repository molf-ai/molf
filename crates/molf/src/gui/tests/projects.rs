//! Projects in the list (S12) and the conversations they offer to resume
//! (S13).

use super::*;

const SETTINGS: &str = r##"{
  "projects": [
    { "name": "app", "path": "/app", "worktrees": ["/app-fix"] },
    { "name": "empty", "path": "/nothing", "color": "#ec4899", "icon": "sparkles" }
  ]
}"##;

/// A window against `daemon` with `settings`, and a terminal in each of
/// `folders` after the first one, which the start opens in `/`.
fn start_in(cx: &mut TestAppContext, daemon: Daemon, settings: &str, folders: &[&str]) -> AnyWindowHandle {
    launch_with_settings(cx, daemon, Some(settings));
    for folder in folders {
        let folder = PathBuf::from(folder);
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                let window = shell.model().windows()[0].id;
                shell.spawn_at(crate::gui::table::LOCAL, folder, Place::Window(window), cx);
            })
        });
        cx.run_until_parked();
    }
    cx.windows()[0]
}

fn listed(cx: &mut TestAppContext) -> Vec<u64> {
    cx.update(|cx| shell::shell(cx).read(cx).listed()).into_iter().map(|key| key.id).collect()
}

/// S12: a session goes under the project whose folder or worktree holds its
/// folder, the rest under "Other"; an empty project still has its head;
/// a click on a head's chevron folds its rows away here, and `ctrl-1..5` counts the
/// rows as the list shows them.
#[gpui_kit::test]
fn sessions_are_filed_under_the_project_that_holds_their_folder(cx: &mut TestAppContext) {
    let window = start_in(cx, Daemon::default(), SETTINGS, &["/app/src", "/app-fix", "/elsewhere"]);
    assert!(has(cx, window, "project-0"));
    assert!(has(cx, window, "project-1"), "an empty project shows its head");
    assert!(has(cx, window, "other-0"), "what no project holds is under Other");
    assert!(has(cx, window, "worktree-fix"), "a worktree's rows under its own line");
    assert_eq!(listed(cx), vec![2, 3, 1, 4], "the project's rows, then the others, each in the person's order");

    press(cx, window, "project-fold-0");
    assert!(!has(cx, window, "session-2"), "folded");
    assert!(has(cx, window, "session-4"), "only that project");
    // At rest a folded head keeps its mark (flof): the chevron is the
    // pointer's.
    let mut vcx = VisualTestContext::from_window(window, cx);
    let away = center(&mut vcx, "session-4");
    vcx.simulate_mouse_move(away, None, Modifiers::default());
    cx.run_until_parked();
    assert!(!has(cx, window, "project-chevron-0"), "a folded head keeps its mark at rest");
    let head = center(&mut vcx, "project-0");
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    cx.run_until_parked();
    assert!(has(cx, window, "project-chevron-0"), "the chevron is the pointer's");
    press(cx, window, "project-fold-0");
    assert!(has(cx, window, "session-2"), "and open again");

    cx.dispatch_action(window, molf_keymap::actions::sessions::ShowNth(1));
    cx.run_until_parked();
    let front = cx.update(|cx| {
        shell::shell(cx).read(cx).model().selected_session(shell::shell(cx).read(cx).model().windows()[0].id)
    });
    assert_eq!(front.map(|s| s.id), Some(2), "the first row shown, not the first created");
}

/// S12, D290: without projects and repositories the list is one folder,
/// "Other"; there is no pinned part, and a pinned session stays where its
/// folder is.
#[gpui_kit::test]
fn without_projects_the_list_is_other(cx: &mut TestAppContext) {
    let window = start_in(cx, Daemon::default(), "{}", &["/app"]);
    assert!(has(cx, window, "other-0"));
    assert!(!has(cx, window, "head-pinned") && !has(cx, window, "pinned-empty"));
    assert!(!has(cx, window, "project-0"));
    pin(cx, 2);
    assert_eq!(listed(cx).len(), 2);
    assert!(has(cx, window, "session-2"), "pinned, it is still under its folder");
}

/// S12, D290: a session in a repository no project holds is filed under
/// the repository as a project of its own — a linked worktree under the
/// main repository's, on a line of its own; "Keep as project" writes it
/// down, and its mark can be chosen.
#[gpui_kit::test]
fn a_repository_is_a_project_of_its_own_until_it_is_kept(cx: &mut TestAppContext) {
    let window = start_in(cx, Daemon::default(), "{}", &["/g/api-fix/src", "/g/api"]);
    let repo = |root: &str, worktree: &str| molf_proto::Repo {
        root: molf_proto::WirePath::from(root),
        worktree: molf_proto::WirePath::from(worktree),
        branch: (root != worktree).then(|| "feature/fix".to_string()),
    };
    change(cx, 2, |info| info.repo = Some(Box::new(repo("/g/api", "/g/api-fix"))));
    change(cx, 3, |info| info.repo = Some(Box::new(repo("/g/api", "/g/api"))));
    assert!(has(cx, window, "project-0"));
    assert!(has(cx, window, "worktree-feature/fix"), "the worktree under the main repository, by its branch");
    assert_eq!(listed(cx), vec![3, 2, 1], "the repository's own rows, its worktree's, then Other");
    let folder = cx.update(|cx| shell::shell(cx).read(cx).list_folders()[0].clone());
    assert_eq!((folder.name.as_str(), folder.icon.as_str()), ("api", "folder-git-2"));
    assert!(shell::projects::COLORS.contains(&folder.color), "a colour of its own");

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_look(&folder, "rocket", 0x9ece6a, cx)));
    cx.run_until_parked();
    let file = cx.update(|cx| std::fs::read_to_string(shell::shell(cx).read(cx).dirs().settings_file())).unwrap();
    assert!(file.contains(r#""path": "/g/api""#) && file.contains(r#""icon": "rocket""#), "{file}");
    assert!(file.contains(r##""color": "#9ece6a""##), "{file}");
    let kept = cx.update(|cx| shell::shell(cx).read(cx).list_folders()[0].clone());
    assert!(kept.project.is_some(), "kept as a project with its mark");
    assert_eq!(listed(cx), vec![3, 2, 1], "and its sessions with it");
}

/// S12: "+" on a project's head — "Terminal", the last of its menu's
/// starts (D445), above the chooser (D460) — opens a terminal in its
/// folder, on its host, and the new session is filed under it.
#[gpui_kit::test]
fn the_plus_of_a_project_opens_a_terminal_in_its_folder(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in(cx, daemon.clone(), SETTINGS, &[]);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let head = center(&mut vcx, "project-1");
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    let plus = center(&mut vcx, "project-new-1");
    vcx.simulate_mouse_move(plus, None, Modifiers::default());
    vcx.simulate_click(plus, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "up up enter");
    cx.run_until_parked();
    let spawned = daemon.0.calls.borrow().iter().rev().find_map(|call| match call {
        Call::Spawn(spawn) => Some(spawn.cwd.display()),
        _ => None,
    });
    assert_eq!(spawned.as_deref(), Some("/nothing"));
    assert_eq!(listed(cx), vec![2, 1], "under the project, ahead of Other");
}

/// D350, D425: a head, a worktree's line and a session's row are laid out
/// the same with the pointer over them and without — their buttons lie
/// over their ends — so a name cut short stays cut where it was and the
/// count stays put; at rest nothing is kept empty for the buttons, so the
/// name reaches the end; the buttons still take a click.
#[gpui_kit::test]
fn the_pointer_over_a_head_a_line_or_a_row_moves_nothing(cx: &mut TestAppContext) {
    const LONG: &str = "a-name-far-too-long-for-any-list-to-show-whole";
    let daemon = Daemon::default();
    let worktree = |path: &str, branch: &str| molf_proto::Worktree {
        path: molf_proto::WirePath::from(path),
        branch: Some(branch.into()),
        locked: false,
        prunable: false,
    };
    *daemon.0.worktrees.borrow_mut() = vec![molf_proto::RepoWorktrees {
        folder: molf_proto::WirePath::from("/app"),
        repo: molf_proto::WirePath::from("/app"),
        worktrees: vec![worktree("/app", "main"), worktree("/app-long", LONG)],
    }];
    let settings =
        format!(r#"{{ "agent": {{ "command": "claude" }}, "projects": [ {{ "name": "{LONG}", "path": "/app" }} ] }}"#);
    let window = start_in(cx, daemon.clone(), &settings, &["/app"]);
    change(cx, 1, |info| info.name = LONG.into());
    let line = leak(format!("worktree-{LONG}"));
    let items = [
        ("project-0", "project-name-0", "project-new-0", px(24.)),
        (line, leak(format!("worktree-name-{LONG}")), leak(format!("worktree-agent-{LONG}")), px(8.)),
        ("session-1", "session-name-1", "stop-1", px(8.)),
    ];
    let mut vcx = VisualTestContext::from_window(window, cx);
    for (item, name, button, end) in items {
        let away = point(px(1.), px(1.));
        vcx.simulate_mouse_move(away, None, Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds(button).is_none(), "{button}: only under the pointer");
        let before = vcx.debug_bounds(name).expect("the name");
        let whole = vcx.debug_bounds(item).expect("the item");
        let (end, content_end) = if item == "session-1" {
            let age = vcx.debug_bounds("session-age-1").expect("the session's age");
            assert!(age.right() > whole.right() - end, "the age reaches the end at rest");
            (end + age.size.width + px(8.), age.right())
        } else {
            (end, before.right())
        };
        assert!(
            before.right() > whole.right() - end,
            "{name}: nothing kept empty after it at rest: {before:?} in {whole:?}"
        );
        let at = center(&mut vcx, item);
        vcx.simulate_mouse_move(at, None, Modifiers::default());
        vcx.run_until_parked();
        let over = vcx.debug_bounds(button).unwrap_or_else(|| panic!("{button} under the pointer"));
        assert!(over.right() <= whole.right() && over.left() < content_end, "{button} lies over the end");
        assert_eq!(vcx.debug_bounds(name), Some(before), "{name} moved as the pointer came");
        assert_eq!(vcx.debug_bounds(item).map(|b| b.size), Some(whole.size), "{item} changed its size");
    }
    let head = center(&mut vcx, "project-0");
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    let plus = center(&mut vcx, "project-new-0");
    vcx.simulate_mouse_move(plus, None, Modifiers::default());
    vcx.simulate_click(plus, Modifiers::default());
    cx.run_until_parked();
    // Its menu's last start: a terminal (D445), above the chooser (D460).
    cx.simulate_keystrokes(window, "up up enter");
    cx.run_until_parked();
    let spawned = daemon.0.calls.borrow().iter().rev().find_map(|call| match call {
        Call::Spawn(spawn) => Some(spawn.cwd.display()),
        _ => None,
    });
    assert_eq!(spawned.as_deref(), Some("/app"), "the button still takes its click");
}

/// S12: a project added and one taken out are edits of `settings.json`,
/// and the list follows them.
#[gpui_kit::test]
fn projects_are_added_and_removed_through_the_settings(cx: &mut TestAppContext) {
    let window = start_in(cx, Daemon::default(), "{}", &["/srv/site/www"]);
    let added = cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.add_project(crate::gui::table::LOCAL, "/srv/site/", "", cx))
    });
    assert_eq!(added, Ok(()));
    cx.run_until_parked();
    assert!(has(cx, window, "project-0"));
    assert_eq!(listed(cx), vec![2, 1]);
    let file = cx.update(|cx| std::fs::read_to_string(shell::shell(cx).read(cx).dirs().settings_file())).unwrap();
    assert!(file.contains(r#""name": "site""#) && file.contains(r#""path": "/srv/site""#), "{file}");

    let again = cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.add_project(crate::gui::table::LOCAL, "/srv/site", "x", cx))
    });
    assert_eq!(again, Err(shell::projects::Refused::Known("site".into())));
    let relative = cx.update(|cx| shell::shell(cx).read(cx).check_folder(crate::gui::table::LOCAL, "srv/site"));
    assert_eq!(relative, Err(shell::projects::Refused::NotAbsolute));

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.add_project_folder(0, "/srv/site-next", cx))).unwrap();
    cx.run_until_parked();
    let folders = cx.update(|cx| shell::shell(cx).read(cx).projects()[0].folders.clone());
    assert_eq!(folders, ["/srv/site", "/srv/site-next"]);

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.remove_project(0, "/srv/site", cx)));
    cx.run_until_parked();
    assert!(!has(cx, window, "project-0"));
    assert_eq!(listed(cx), vec![1, 2]);
}

/// S13: the daemon's past conversations under a project are lines under its
/// sessions, newest first, as many as `sidebar.conversations`; a click
/// opens a terminal in the conversation's folder to resume it.
#[gpui_kit::test]
fn a_project_offers_its_past_conversations_to_resume(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let conversation = |id: &str, cwd: &str, modified| molf_proto::Conversation {
        agent: "claude".into(),
        id: id.into(),
        cwd: molf_proto::WirePath::from(cwd),
        title: format!("talk {id}"),
        modified,
        config_dir: None,
        repo: None,
    };
    *daemon.0.conversations.borrow_mut() = vec![
        conversation("c3", "/app-fix", 30),
        conversation("c2", "/app/src", 20),
        conversation("c1", "/app", 10),
        conversation("other", "/elsewhere", 5),
    ];
    let settings = r#"{ "sidebar": { "conversations": 2 },
        "projects": [ { "name": "app", "path": "/app", "worktrees": ["/app-fix"] } ] }"#;
    let window = start_in(cx, daemon.clone(), settings, &[]);
    let asked = daemon.0.calls.borrow().iter().any(|call| {
        matches!(call, Call::Conversations { folders, .. } if folders.iter().map(|f| f.display()).collect::<Vec<_>>() == ["/app", "/app-fix"])
    });
    assert!(asked, "the daemon is asked about the project's folders");
    assert!(has(cx, window, "conversation-c3"));
    assert!(has(cx, window, "conversation-c2"));
    assert!(!has(cx, window, "conversation-c1"), "two, as the setting says");
    assert!(!has(cx, window, "conversation-other"), "not the project's");

    press(cx, window, "conversation-c2");
    let spawned = daemon.0.calls.borrow().iter().rev().find_map(|call| match call {
        Call::Spawn(spawn) => Some(spawn.cwd.display()),
        _ => None,
    });
    assert_eq!(spawned.as_deref(), Some("/app/src"), "resumed where it ran");
}

/// D441: a project whose folder holds other repositories — `~/Git` — does
/// not offer their past conversations: one in a repository nested in it is
/// not under the project, and is under that repository once it has a head
/// of its own, as its session is; one in no repository stays the project's.
#[gpui_kit::test]
fn a_conversation_in_a_nested_repository_is_not_the_project_s(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let repo = |path: &str| molf_proto::Repo {
        root: molf_proto::WirePath::from(path),
        worktree: molf_proto::WirePath::from(path),
        branch: None,
    };
    let conversation = |id: &str, cwd: &str, repo: Option<molf_proto::Repo>| molf_proto::Conversation {
        agent: "claude".into(),
        id: id.into(),
        cwd: molf_proto::WirePath::from(cwd),
        title: format!("talk {id}"),
        modified: 10,
        config_dir: None,
        repo,
    };
    *daemon.0.conversations.borrow_mut() = vec![
        conversation("nested", "/g/neurosima/src", Some(repo("/g/neurosima"))),
        conversation("loose", "/g/notes", None),
    ];
    let settings = r#"{ "sidebar": { "conversations": 5 },
        "projects": [ { "name": "opolelink", "path": "/g" } ] }"#;
    let window = start_in(cx, daemon, settings, &["/g/neurosima/src"]);
    let offered = |cx: &mut TestAppContext, group: usize| {
        cx.update(|cx| {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            let folders = shell.list_folders();
            shell.conversations_of(&folders, group).into_iter().map(|c| c.id.clone()).collect::<Vec<_>>()
        })
    };
    assert!(has(cx, window, "conversation-loose"), "in no repository: the project's");
    assert!(!has(cx, window, "conversation-nested"), "another repository's, not the project's");
    assert_eq!(offered(cx, 0), ["loose"]);

    change(cx, 2, |info| info.repo = Some(Box::new(repo("/g/neurosima"))));
    assert_eq!(listed(cx), vec![2, 1], "the session under its repository's head, then Other");
    let head = cx.update(|cx| shell::shell(cx).read(cx).list_folders()[1].clone());
    assert_eq!((head.name.as_str(), head.project.is_none()), ("neurosima", true), "the repository's own head");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).list_folders()[0].rows.is_empty()), "none under the project");
    assert_eq!(offered(cx, 0), ["loose"], "still not the project's");
    assert_eq!(offered(cx, 1), ["nested"], "under its repository");
    assert!(has(cx, window, "conversation-nested"));
}

/// D446: a conversation in a worktree beside a project's repository —
/// `/g/app-fix` of `/g/app` — goes where a session there goes: under the
/// project `/g/app`, by its repository's root, not under `/g` around it and
/// not nowhere.
#[gpui_kit::test]
fn a_conversation_in_a_sibling_worktree_is_its_repository_project_s(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let conversation = |id: &str, cwd: &str, root: &str, worktree: &str| molf_proto::Conversation {
        agent: "claude".into(),
        id: id.into(),
        cwd: molf_proto::WirePath::from(cwd),
        title: format!("talk {id}"),
        modified: 10,
        config_dir: None,
        repo: Some(molf_proto::Repo {
            root: molf_proto::WirePath::from(root),
            worktree: molf_proto::WirePath::from(worktree),
            branch: None,
        }),
    };
    *daemon.0.conversations.borrow_mut() = vec![conversation("fix", "/g/app-fix/src", "/g/app", "/g/app-fix")];
    let settings = r#"{ "sidebar": { "conversations": 5 },
        "projects": [ { "name": "opolelink", "path": "/g" }, { "name": "app", "path": "/g/app" } ] }"#;
    let window = start_in(cx, daemon, settings, &[]);
    let offered = |cx: &mut TestAppContext, group: usize| {
        cx.update(|cx| {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            let folders = shell.list_folders();
            shell.conversations_of(&folders, group).into_iter().map(|c| c.id.clone()).collect::<Vec<_>>()
        })
    };
    assert!(has(cx, window, "conversation-fix"), "shown");
    assert_eq!(offered(cx, 0), Vec::<String>::new(), "not the folder around it");
    assert_eq!(offered(cx, 1), ["fix"], "the project of its repository");
}

fn agent(state: molf_proto::AgentState, seen: bool) -> Option<molf_proto::AgentInfo> {
    Some(molf_proto::AgentInfo { background: 0, name: "claude".into(), state, what: None, seen })
}

/// D390: a head says what its agents are doing — how many work, wait or
/// finished unseen — folded or not, "Other" too; a count only past one,
/// and nothing for a folder whose agents want nothing.
#[gpui_kit::test]
fn a_head_says_what_its_agents_are_doing_folded_or_not(cx: &mut TestAppContext) {
    use molf_proto::AgentState::{Done, Waiting, Working};
    let window = start_in(cx, Daemon::default(), SETTINGS, &["/app/src", "/app", "/app", "/elsewhere"]);
    change(cx, 2, |info| info.agent = agent(Working, false));
    change(cx, 3, |info| info.agent = agent(Working, false));
    change(cx, 4, |info| info.agent = agent(Waiting, false));
    // Not the session in front, which is looked at as it finishes.
    change(cx, 1, |info| info.agent = agent(Done, false));
    for selector in ["project-0-activity", "project-0-activity-working-2", "project-0-activity-waiting"] {
        assert!(has(cx, window, selector), "{selector}");
    }
    assert!(!has(cx, window, "project-0-activity-waiting-1"), "one is said by the glyph alone");
    assert!(!has(cx, window, "project-0-activity-done"));
    assert!(has(cx, window, "other-0-activity-done"), "Other says it too");
    assert!(!has(cx, window, "project-1-activity"), "an empty project says nothing");

    press(cx, window, "project-fold-0");
    assert!(!has(cx, window, "session-2"), "folded");
    assert!(has(cx, window, "project-0-activity-working-2"), "and still says what goes on inside");
    assert!(has(cx, window, "project-0-activity-waiting"));

    change(cx, 1, |info| info.agent = agent(Done, true));
    assert!(!has(cx, window, "other-0-activity"), "a finished turn looked at is quiet");
    change(cx, 4, |info| info.agent = agent(Working, false));
    assert!(has(cx, window, "project-0-activity-working-3"));
    assert!(!has(cx, window, "project-0-activity-waiting"));
}

/// D390: in a list at its narrowest the name gives way beside the glyphs,
/// and the count at the end of the head stays whole.
#[gpui_kit::test]
fn a_narrow_list_keeps_the_glyphs_and_the_count(cx: &mut TestAppContext) {
    use molf_proto::AgentState::{Done, Waiting, Working};
    let settings = r#"{ "projects": [ { "name": "nuder-brain", "path": "/app" } ] }"#;
    let window = start_in(cx, Daemon::default(), settings, &["/app", "/app", "/app", "/app"]);
    // All three glyphs, one with its count: the widest a head gets.
    change(cx, 2, |info| info.agent = agent(Working, false));
    change(cx, 3, |info| info.agent = agent(Working, false));
    // Not the session in front, which is looked at as it finishes.
    change(cx, 4, |info| info.agent = agent(Done, false));
    change(cx, 5, |info| info.agent = agent(Waiting, false));
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_resize(gpui_kit::size(px(500.), px(600.)));
    vcx.run_until_parked();
    let head = vcx.debug_bounds("project-0").expect("the head");
    assert!(head.size.width < px(200.), "the list at its narrowest: {head:?}");
    let count = vcx.debug_bounds("project-count-0").expect("the count");
    let glyphs = vcx.debug_bounds("project-0-activity").expect("the glyphs");
    assert!(vcx.debug_bounds("project-0-activity-done").is_some(), "all three");
    assert!(count.right() <= head.right(), "the count is whole: {count:?} in {head:?}");
    assert!(glyphs.right() <= count.left(), "the glyphs before it: {glyphs:?}, {count:?}");
}

/// D391: the worktrees nobody works in fold into one line under the ones
/// sessions work in; a click shows them, another folds them; a lone one is
/// shown as it is; "Show all worktrees" shows the tools' too, unfolded.
#[gpui_kit::test]
fn idle_worktrees_fold_into_one_line(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let worktree = |path: &str, branch: &str| molf_proto::Worktree {
        path: molf_proto::WirePath::from(path),
        branch: Some(branch.into()),
        locked: false,
        prunable: false,
    };
    *daemon.0.worktrees.borrow_mut() = vec![molf_proto::RepoWorktrees {
        folder: molf_proto::WirePath::from("/app"),
        repo: molf_proto::WirePath::from("/app"),
        worktrees: vec![
            worktree("/app", "main"),
            worktree("/app-busy", "busy"),
            worktree("/app-b", "b"),
            worktree("/app-c", "c"),
            worktree("/app/.claude/worktrees/wf_1", "wf_1"),
        ],
    }];
    let settings = r#"{ "projects": [ { "name": "app", "path": "/app" } ] }"#;
    let window = start_in(cx, daemon.clone(), settings, &["/app-busy"]);
    change(cx, 2, |info| {
        info.repo = Some(Box::new(molf_proto::Repo {
            root: molf_proto::WirePath::from("/app"),
            worktree: molf_proto::WirePath::from("/app-busy"),
            branch: Some("busy".into()),
        }))
    });
    assert!(has(cx, window, "worktree-busy") && has(cx, window, "session-2"), "a line with its session");
    assert!(has(cx, window, "worktrees-idle-0"), "the idle ones folded into one line");
    assert!(!has(cx, window, "worktree-b") && !has(cx, window, "worktree-c"));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (busy, idle) = (center(&mut vcx, "worktree-busy"), center(&mut vcx, "worktrees-idle-0"));
    assert!(busy.y < idle.y, "under the one sessions work in");

    press(cx, window, "worktrees-idle-0");
    assert!(has(cx, window, "worktree-b") && has(cx, window, "worktree-c"), "opened here");
    assert!(!has(cx, window, "worktree-wf_1"), "a tool's own still waits for Show all");
    press(cx, window, "worktrees-idle-0");
    assert!(!has(cx, window, "worktree-b"), "folded again");

    let list = cx.update(|cx| {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        shell.layout.windows.values().next().map(|(_, view)| view.read(cx).list().clone()).unwrap()
    });
    let folder = cx.update(|cx| shell::shell(cx).read(cx).list_folders()[0].clone());
    cx.update(|cx| list.update(cx, |list, cx| list.toggle_all_worktrees_of(&folder, cx)));
    assert!(has(cx, window, "worktree-wf_1") && has(cx, window, "worktree-b"), "all of them, unfolded");
    cx.update(|cx| list.update(cx, |list, cx| list.toggle_all_worktrees_of(&folder, cx)));
    assert!(!has(cx, window, "worktree-wf_1") && !has(cx, window, "worktree-b"), "back to the fold");

    // Down to one idle worktree: a line of its own, nothing folded.
    daemon.0.worktrees.borrow_mut()[0].worktrees.retain(|w| w.branch.as_deref() != Some("c"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.ask_worktrees(None, true, cx)));
    cx.run_until_parked();
    assert!(has(cx, window, "worktree-b") && !has(cx, window, "worktrees-idle-0"));
}

/// D392: while an agent works in a project its past conversations are not
/// listed under it — the newest is most likely that agent's own — and
/// they come back when no agent is left there.
#[gpui_kit::test]
fn conversations_wait_while_an_agent_works_in_the_project(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.conversations.borrow_mut() = vec![molf_proto::Conversation {
        agent: "claude".into(),
        id: "c1".into(),
        cwd: molf_proto::WirePath::from("/app"),
        title: "talk c1".into(),
        modified: 10,
        config_dir: None,
        repo: None,
    }];
    let settings = r#"{ "sidebar": { "conversations": 1 }, "projects": [ { "name": "app", "path": "/app" } ] }"#;
    let window = start_in(cx, daemon.clone(), settings, &["/app/src"]);
    assert!(has(cx, window, "conversation-c1"), "a plain shell there: the way back in is shown");
    change(cx, 2, |info| info.agent = agent(molf_proto::AgentState::Working, false));
    assert!(!has(cx, window, "conversation-c1"), "an agent works there");
    change(cx, 2, |info| info.agent = None);
    assert!(has(cx, window, "conversation-c1"), "and back once it has gone");
}

/// D433: a session's row is one line laid out as the conversation's line
/// under it — the same height, its glyph in the column of their icon, its
/// name where their titles start, its ports on that line before its age —
/// and the conversation, which nothing runs, is the one dimmed.
#[gpui_kit::test]
fn a_row_is_one_line_laid_out_as_a_conversation_s(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.conversations.borrow_mut() = vec![molf_proto::Conversation {
        agent: "claude".into(),
        id: "c1".into(),
        cwd: molf_proto::WirePath::from("/app"),
        title: "talk c1".into(),
        modified: 10,
        config_dir: None,
        repo: None,
    }];
    let settings = r#"{ "projects": [ { "name": "app", "path": "/app" } ] }"#;
    let window = start_in(cx, daemon, settings, &["/app"]);
    change(cx, 2, |info| info.ports = Some(Box::new(vec![3000])));
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let mut at = |selector: &'static str| vcx.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}"));
    let (row, line) = (at("session-2"), at("conversation-c1"));
    assert_eq!(row.size.height, line.size.height, "one line, as a conversation's");
    assert_eq!(row.size.height, px(crate::gui::look::ROW_HEIGHT));
    assert!(row.top() < line.top(), "the row over the conversations");
    let (glyph, icon) = (at("session-glyph-2"), at("conversation-icon-c1"));
    assert!((glyph.center().x - icon.center().x).abs() < px(0.5), "one column: {glyph:?}, {icon:?}");
    let (name, title) = (at("session-name-2"), at("conversation-title-c1"));
    assert!((name.left() - title.left()).abs() < px(0.5), "the texts start together: {name:?}, {title:?}");
    let (port, age) = (at("port-2-3000"), at("session-age-2"));
    assert!(port.top() >= row.top() && port.bottom() <= row.bottom(), "the port on the line: {port:?}");
    assert!(name.right() <= port.left() && port.right() <= age.left(), "name, port, age: {port:?}, {age:?}");
    at("conversation-dimmed-c1");
    assert!(vcx.debug_bounds("session-dimmed-2").is_none(), "a session running here is not dimmed");
}

/// D393: a mark that is a favicon or an image is fetched once into the
/// state folder and drawn there; one that cannot be had shows the
/// project's initial, as one still on its way does.
#[gpui_kit::test]
fn a_project_marked_with_an_image_shows_it_once_it_is_fetched(cx: &mut TestAppContext) {
    let settings = r##"{ "projects": [
        { "name": "web", "path": "/web", "icon": "favicon:ok.test" },
        { "name": "gone", "path": "/gone", "icon": "favicon:nowhere.test" },
        { "name": "pic", "path": "/pic", "icon": "url:https://ok.example/p.png", "color": "#9ece6a" },
        { "name": "plain", "path": "/plain", "icon": "sparkles" }
    ] }"##;
    let window = start_in(cx, Daemon::default(), settings, &[]);
    assert!(has(cx, window, "project-mark-0-image"), "the favicon");
    assert!(!has(cx, window, "project-mark-0-initial"), "drawn, not stood in for");
    assert!(has(cx, window, "project-mark-1-initial") && !has(cx, window, "project-mark-1-image"), "not to be had");
    assert!(has(cx, window, "project-mark-2-image"), "an image by its address");
    assert!(!has(cx, window, "project-mark-3-image") && !has(cx, window, "project-mark-3-initial"), "an icon");
    let state = cx.update(|cx| shell::shell(cx).read(cx).dirs().state.clone());
    let kept = crate::gui::shell::images::cached(&state, "https://www.google.com/s2/favicons?sz=64&domain=ok.test");
    assert_eq!(std::fs::read(kept).unwrap(), crate::gui::shell::images::tests::PIXEL, "kept in the state folder");
}

/// D431: a folded head keeps its mark — a favicon here, the folder icon
/// on "Other" — at rest, as an open one does; the chevron takes the mark's
/// place, in the same box, only while the pointer is over the head, and
/// the mark comes back when it leaves.
#[gpui_kit::test]
fn a_folded_head_keeps_its_mark_and_shows_the_chevron_only_under_the_pointer(cx: &mut TestAppContext) {
    let settings = r##"{ "projects": [ { "name": "web", "path": "/web", "icon": "favicon:ok.test" } ] }"##;
    let window = start_in(cx, Daemon::default(), settings, &["/web"]);
    let away = point(px(1.), px(1.));
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let open = vcx.debug_bounds("project-mark-0").expect("an open head's mark at rest");
    assert!(vcx.debug_bounds("project-mark-0-image").is_some(), "the favicon itself");
    assert!(vcx.debug_bounds("project-chevron-0").is_none(), "no chevron at rest");

    let head = center(&mut vcx, "project-0");
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    vcx.run_until_parked();
    let chevron = vcx.debug_bounds("project-chevron-0").expect("the chevron under the pointer");
    assert_eq!(chevron, open, "in the mark's own box");
    assert!(vcx.debug_bounds("project-mark-0").is_none(), "in place of the mark");
    // The head's click switches its workspace (D430); the chevron folds.
    assert!(vcx.debug_bounds("session-2").is_some(), "open before the click");
    vcx.simulate_click(chevron.center(), Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("session-2").is_none(), "folded");
    assert_eq!(vcx.debug_bounds("project-chevron-0"), Some(chevron), "still the chevron while the pointer stays");

    vcx.simulate_mouse_move(away, None, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(vcx.debug_bounds("project-mark-0"), Some(open), "folded, the mark at rest, where it was");
    assert!(vcx.debug_bounds("project-mark-0-image").is_some(), "the favicon, not a chevron in its place");
    assert!(vcx.debug_bounds("project-chevron-0").is_none());

    vcx.simulate_mouse_move(head, None, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(vcx.debug_bounds("project-chevron-0"), Some(open), "and the chevron again under the pointer");
    assert!(vcx.debug_bounds("project-mark-0").is_none());

    // "Other", where the start's terminal in `/` is, the same with its
    // folder icon.
    vcx.simulate_mouse_move(away, None, Modifiers::default());
    vcx.run_until_parked();
    let other = vcx.debug_bounds("other-mark-0").expect("Other's folder icon at rest");
    assert!(vcx.debug_bounds("other-chevron-0").is_none(), "no chevron at rest");
    assert!(vcx.debug_bounds("session-1").is_some(), "Other open");
    let head = center(&mut vcx, "other-0");
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    vcx.run_until_parked();
    let chevron = vcx.debug_bounds("other-chevron-0").expect("Other's chevron under the pointer");
    assert_eq!(chevron, other, "in the icon's own box");
    assert!(vcx.debug_bounds("other-mark-0").is_none(), "in place of the icon");
    vcx.simulate_click(chevron.center(), Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("session-1").is_none(), "Other folded");
    vcx.simulate_mouse_move(away, None, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(vcx.debug_bounds("other-mark-0"), Some(other), "folded, its icon at rest, where it was");
    assert!(vcx.debug_bounds("other-chevron-0").is_none());
}

/// D393: "Change icon…" takes a website's domain for its favicon: Enter
/// writes `favicon:<domain>` into the project, and the head shows it; a
/// domain that is none stays in the dialog with the reason.
#[gpui_kit::test]
fn the_picker_takes_a_website_for_its_favicon(cx: &mut TestAppContext) {
    let window = start_in(cx, Daemon::default(), SETTINGS, &[]);
    let folder = cx.update(|cx| shell::shell(cx).read(cx).list_folders()[0].clone());
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.update(|window, cx| crate::gui::sessions::look_picker::open(folder, window, cx));
    vcx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window, cx);
    let field = center(&mut vcx, "look-favicon");
    vcx.simulate_click(field, Modifiers::default());
    vcx.simulate_input("not a domain");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(dialog_open(cx, window), "still open");
    assert!(has(cx, window, "look-image-refused"), "refused, in the dialog");
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_keystrokes("ctrl-a backspace");
    vcx.simulate_input("https://OK.test/");
    vcx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window), "written and closed");
    let file = cx.update(|cx| std::fs::read_to_string(shell::shell(cx).read(cx).dirs().settings_file())).unwrap();
    assert!(file.contains(r#""icon": "favicon:ok.test""#), "{file}");
    assert!(has(cx, window, "project-mark-0-image"), "and the head shows it");
}

/// D437: a project is renamed in place, as a session is: a double click on
/// its head (or "Rename" in its menu), the new name, Enter — into its entry
/// of `projects`. Escape leaves the name as it was.
#[gpui_kit::test]
fn a_project_is_renamed_in_place(cx: &mut TestAppContext) {
    let window = start_in(cx, Daemon::default(), SETTINGS, &["/app/src"]);
    let names = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).projects().into_iter().map(|p| p.name).collect::<Vec<_>>())
    };
    let mut vcx = VisualTestContext::from_window(window, cx);
    let name = center(&mut vcx, "project-name-0");
    double_click(&mut vcx, name);
    assert!(has(cx, window, "project-rename-0"), "the name's field");
    cx.simulate_input(window, "web app");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(!has(cx, window, "project-rename-0"), "the field is gone");
    let file = cx.update(|cx| std::fs::read_to_string(shell::shell(cx).read(cx).dirs().settings_file())).unwrap();
    assert!(file.contains(r#""name": "web app""#) && file.contains(r#""path": "/app""#), "{file}");
    assert_eq!(names(cx)[0], "web app");

    let mut vcx = VisualTestContext::from_window(window, cx);
    let name = center(&mut vcx, "project-name-0");
    double_click(&mut vcx, name);
    cx.simulate_input(window, "never mind");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert!(!has(cx, window, "project-rename-0"));
    assert_eq!(names(cx)[0], "web app", "Escape changes nothing");
}
