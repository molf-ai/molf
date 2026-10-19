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
/// a click on a head folds its rows away here, and `ctrl-1..5` counts the
/// rows as the list shows them.
#[gpui_kit::test]
fn sessions_are_filed_under_the_project_that_holds_their_folder(cx: &mut TestAppContext) {
    let window = start_in(cx, Daemon::default(), SETTINGS, &["/app/src", "/app-fix", "/elsewhere"]);
    assert!(has(cx, window, "project-0"));
    assert!(has(cx, window, "project-1"), "an empty project shows its head");
    assert!(has(cx, window, "other-0"), "what no project holds is under Other");
    assert!(has(cx, window, "worktree-fix"), "a worktree's rows under its own line");
    assert_eq!(listed(cx), vec![2, 3, 1, 4], "the project's rows, then the others, each in the person's order");

    press(cx, window, "project-0");
    assert!(!has(cx, window, "session-2"), "folded");
    assert!(has(cx, window, "session-4"), "only that project");
    press(cx, window, "project-0");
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

/// S12: "+" on a project's head opens a terminal in its folder, on its host,
/// and the new session is filed under it.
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
