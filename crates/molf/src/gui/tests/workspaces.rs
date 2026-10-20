//! W13 through the real window: ownership, asynchronous placement and the
//! sidebar's project identity, with worktrees sharing their whole project.

use super::*;
use molf_keymap::actions::workspace as actions;
use molf_layout::Space;
use molf_proto::{AgentInfo, AgentState, Spawn, WirePath};

const SETTINGS: &str = r#"{
  "projects": [
    { "name": "app", "path": "/app", "worktrees": ["/app-fix"] },
    { "name": "api", "path": "/api" },
    { "name": "empty", "path": "/nothing" }
  ]
}"#;

fn space(root: &str) -> Option<Space> {
    Some(Space { host: 0, root: Some(root.into()) })
}

fn seed(daemon: &Daemon, folders: &[&str]) {
    for folder in folders {
        daemon.0.answer(Call::Spawn(Spawn {
            cwd: WirePath::from(*folder),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            name: None,
        }));
    }
}

fn legacy() -> molf_layout::Workspace {
    let mut ws = molf_layout::Workspace::new();
    let window = ws.windows()[0].id;
    ws.show_list(window, molf_layout::ListEdge::Left).unwrap();
    for id in 1..=4 {
        ws.open(SessionId::new(0, id), Place::Window(window)).unwrap();
    }
    ws.select(ws.tab_of(SessionId::new(0, 1)).unwrap()).unwrap();
    ws
}

fn start_projects(cx: &mut TestAppContext, daemon: &Daemon, settings: &str) -> AnyWindowHandle {
    seed(daemon, &["/app", "/app-fix", "/api", "/elsewhere"]);
    let windows = serde_json::json!({"version": 1, "layout": legacy()}).to_string();
    launch_with_files(cx, daemon.clone(), Some(settings), Some(&windows));
    cx.windows()[0]
}

fn on_view(cx: &mut TestAppContext) -> Option<Space> {
    model(cx).windows()[0].space().cloned()
}

fn tabs(cx: &mut TestAppContext) -> Vec<u64> {
    model(cx).windows()[0].tabs().filter_map(|tab| tab.session().map(|key| key.id)).collect()
}

fn enter(cx: &mut TestAppContext, root: &str) {
    let space = space(root);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let window = shell.model().windows()[0].id;
            shell.enter_space(window, space, cx);
        })
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn clicking_a_row_of_another_project_shows_only_its_tabs(cx: &mut TestAppContext) {
    let window = start_projects(cx, &Daemon::default(), SETTINGS);
    assert_eq!(tabs(cx), [1, 2], "the project's linked worktree shares its tree");
    press(cx, window, "session-3");
    let ws = model(cx);
    assert_eq!(on_view(cx), space("/api"));
    assert!(!has(cx, window, tab_selector(&ws, 1)));
    assert!(has(cx, window, tab_selector(&ws, 3)));
    assert!(has(cx, window, "session-1"), "the sidebar stays whole");
    assert!(has(cx, window, "foot-project"));
    assert_eq!(VisualTestContext::from_window(window, cx).window_title().as_deref(), Some("api — flof"));
    press(cx, window, "session-2");
    assert_eq!(tabs(cx), [1, 2]);
    press(cx, window, "project-1");
    press(cx, window, "project-0");
    let ws = model(cx);
    assert_eq!(ws.selected_session(ws.windows()[0].id), Some(SessionId::new(0, 2)), "selection survives switches");
}

#[gpui_kit::test]
fn a_head_switches_and_only_its_chevron_folds(cx: &mut TestAppContext) {
    let window = start_projects(cx, &Daemon::default(), SETTINGS);
    press(cx, window, "project-1");
    assert_eq!(on_view(cx), space("/api"));
    assert!(has(cx, window, "session-3"));
    press(cx, window, "project-fold-0");
    assert_eq!(on_view(cx), space("/api"), "folding never switches");
    assert!(!has(cx, window, "session-1"));
    press(cx, window, "project-0");
    assert_eq!(on_view(cx), space("/app"));
    assert!(!has(cx, window, "session-1"), "switching never unfolds");
    press(cx, window, "project-fold-0");
    assert!(has(cx, window, "session-1"));
}

#[gpui_kit::test]
fn a_tab_stays_on_cd_and_follows_its_row_when_shown(cx: &mut TestAppContext) {
    let window = start_projects(cx, &Daemon::default(), SETTINGS);
    let tab = model(cx).tab_of(SessionId::new(0, 1)).unwrap();
    change(cx, 1, |info| info.cwd = WirePath::from("/api/src"));
    assert_eq!(on_view(cx), space("/app"));
    assert_eq!(tabs(cx), [1, 2], "cd does not move a tab");
    press(cx, window, "session-1");
    let ws = model(cx);
    assert_eq!(on_view(cx), space("/api"));
    assert_eq!(ws.tab_of(SessionId::new(0, 1)), Some(tab), "re-homing keeps the tab identity");
    assert_eq!(tabs(cx), [1, 3]);
    press(cx, window, "project-0");
    assert_eq!(tabs(cx), [2]);
}

#[gpui_kit::test]
fn explicit_placement_joins_the_destination_project(cx: &mut TestAppContext) {
    let window = start_projects(cx, &Daemon::default(), SETTINGS);
    let here = model(cx).windows()[0].id;
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.show_at(SessionId::new(0, 3), Place::Window(here), cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(on_view(cx), space("/app"));
    assert_eq!(tabs(cx), [1, 2, 3], "Bring here may mix project folders");
    // The same placement operation handles drops, including a parked tab.
    enter(cx, "/api");
    let parked = model(cx).tab_of(SessionId::new(0, 2)).unwrap();
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.drop_at(shell::Dragged::Tab(parked), Place::Window(here), cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(tabs(cx), [2]);
    press(cx, window, "session-3");
    assert_eq!(tabs(cx), [2, 3], "a row reveal corrects the earlier explicit placement");
}

#[gpui_kit::test]
fn a_new_terminal_opens_in_the_empty_project_on_view(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_projects(cx, &daemon, SETTINGS);
    press(cx, window, "project-2");
    assert_eq!(on_view(cx), space("/nothing"));
    assert!(tabs(cx).is_empty());
    assert!(has(cx, window, "island-empty"));
    cx.dispatch_action(window, actions::NewTerminal);
    cx.run_until_parked();
    assert_eq!(tabs(cx), [5]);
    let cwd = daemon.0.calls.borrow().iter().rev().find_map(|call| match call {
        Call::Spawn(spawn) => Some(spawn.cwd.display()),
        _ => None,
    });
    assert_eq!(cwd.as_deref(), Some("/nothing"));
    assert_eq!(on_view(cx), space("/nothing"));
}

#[gpui_kit::test]
fn an_empty_project_keeps_the_sidebar_on_the_right(cx: &mut TestAppContext) {
    let window = start_projects(cx, &Daemon::default(), SETTINGS);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let here = shell.model().windows()[0].id;
            shell.apply(cx, |ws| {
                ws.hide_list(here).unwrap();
                ws.show_list(here, molf_layout::ListEdge::Right).unwrap();
            });
        })
    });
    cx.run_until_parked();
    press(cx, window, "project-2");
    let mut vcx = VisualTestContext::from_window(window, cx);
    let sidebar = vcx.debug_bounds("sidebar").unwrap();
    let island = vcx.debug_bounds("island-empty").unwrap();
    assert!(sidebar.left() > island.right(), "the empty island stays to the left of its sidebar");
    cx.dispatch_action(window, actions::NewTerminal);
    cx.run_until_parked();
    assert_eq!(model(cx).windows()[0].list_edge(), molf_layout::ListEdge::Right);
    press(cx, window, "project-0");
    assert_eq!(model(cx).windows()[0].list_edge(), molf_layout::ListEdge::Right);
}

#[gpui_kit::test]
fn a_terminal_asked_for_lands_in_its_project_after_a_switch(cx: &mut TestAppContext) {
    let window = start_projects(cx, &Daemon::default(), SETTINGS);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let w = &shell.model().windows()[0];
            let (here, group) = (w.id, w.active_group());
            shell.spawn_at(0, PathBuf::from("/app"), Place::Group { group, index: None }, cx);
            shell.enter_space(here, space("/api"), cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(on_view(cx), space("/api"));
    assert_eq!(tabs(cx), [3], "the reply does not switch back or use a now-parked group");
    let ws = model(cx);
    let new = ws.tab_of(SessionId::new(0, 5)).unwrap();
    assert_eq!(ws.windows()[0].space_of_tab(new), Some(space("/app").as_ref()));
    assert!(!has(cx, window, tab_selector(&ws, 5)));
    press(cx, window, "project-0");
    assert_eq!(tabs(cx), [1, 2, 5]);
}

#[gpui_kit::test]
fn splits_belong_to_their_project(cx: &mut TestAppContext) {
    let window = start_projects(cx, &Daemon::default(), SETTINGS);
    cx.dispatch_action(window, actions::SplitRight);
    cx.run_until_parked();
    let before = model(cx);
    let active = before.windows()[0].active_group();
    let terminal_rects = |ws: &molf_layout::Workspace| {
        let w = &ws.windows()[0];
        w.rects().into_iter().filter(|(id, _)| !w.group(*id).unwrap().only_list()).collect::<Vec<_>>()
    };
    let rects = terminal_rects(&before);
    assert_eq!(terminal_groups(&before, 0), 2);
    press(cx, window, "project-1");
    assert_eq!(terminal_groups(&model(cx), 0), 1);
    press(cx, window, "project-0");
    let after = model(cx);
    assert_eq!(after.windows()[0].active_group(), active);
    assert_eq!(terminal_rects(&after), rects, "split geometry and sidebar width survive");
    assert_eq!(after.selected_session(after.windows()[0].id), Some(SessionId::new(0, 5)));
    press(cx, window, "session-3");
    press(cx, window, "project-0");
    assert_eq!(model(cx).windows()[0].active_group(), active, "row switches keep the front split too");
}

#[gpui_kit::test]
fn next_and_previous_project_walk_the_folders(cx: &mut TestAppContext) {
    let window = start_projects(cx, &Daemon::default(), SETTINGS);
    cx.simulate_keystrokes(window, "ctrl-alt-pagedown");
    assert_eq!(on_view(cx), space("/api"));
    cx.simulate_keystrokes(window, "ctrl-alt-pagedown");
    assert_eq!(on_view(cx), Some(Space { host: 0, root: None }), "skip the empty project");
    cx.simulate_keystrokes(window, "ctrl-alt-pagedown");
    assert_eq!(on_view(cx), space("/app"), "wrap in sidebar order");
    cx.update(|cx| {
        assert!(molf_keymap::install(cx, &molf_keymap::load(molf_platform::Platform::MacOs, None)).is_empty());
    });
    cx.simulate_keystrokes(window, "cmd-shift-down");
    assert_eq!(on_view(cx), space("/api"));
    cx.simulate_keystrokes(window, "cmd-shift-up");
    assert_eq!(on_view(cx), space("/app"));
    cx.dispatch_action(window, actions::SwitchProject);
    cx.run_until_parked();
    assert!(dialog_open(cx, window));
    cx.simulate_keystrokes(window, "e m p t y enter");
    assert_eq!(on_view(cx), space("/nothing"), "the picker includes empty projects");
}

#[gpui_kit::test]
fn a_waiting_agent_in_another_project_marks_its_head(cx: &mut TestAppContext) {
    let window = start_projects(cx, &Daemon::default(), SETTINGS);
    change(cx, 3, |info| {
        info.agent = Some(AgentInfo {
            background: 0,
            name: "claude".into(),
            state: AgentState::Waiting,
            what: None,
            seen: false,
        })
    });
    assert!(has(cx, window, "project-attention-1"));
    assert!(has(cx, window, "project-1-activity-waiting"), "existing counters remain");
    press(cx, window, "project-fold-1");
    assert!(has(cx, window, "project-attention-1"));
    assert!(!has(cx, window, "session-3"));
}

#[gpui_kit::test]
fn a_notification_of_another_project_switches_to_it(cx: &mut TestAppContext) {
    let window = start_projects(cx, &Daemon::default(), SETTINGS);
    cx.update(|cx| cx.set_app_identity("molf", "molf"));
    change(cx, 3, |info| {
        info.agent = Some(AgentInfo {
            background: 0,
            name: "claude".into(),
            state: AgentState::Waiting,
            what: None,
            seen: false,
        })
    });
    let notes = cx.shown_system_notifications();
    let note = notes.last().expect("a notification for the parked project");
    cx.simulate_system_notification_response(gpui_kit::SystemNotificationResponse {
        tag: note.tag.clone(),
        action_id: None,
    });
    cx.run_until_parked();
    assert_eq!(on_view(cx), space("/api"));
    let ws = model(cx);
    assert!(has(cx, window, tab_selector(&ws, 3)));
}

#[gpui_kit::test]
fn windows_json_without_spaces_is_sorted_when_each_host_arrives(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    seed(&daemon, &["/app", "/app-fix", "/api", "/elsewhere"]);
    let mut ws = legacy();
    let here = ws.windows()[0].id;
    ws.open(SessionId::new(7, 1), Place::Window(here)).unwrap();
    ws.select(ws.tab_of(SessionId::new(0, 1)).unwrap()).unwrap();
    let file = serde_json::json!({"version": 1, "hosts": {"7": "slow-devbox"}, "layout": ws}).to_string();
    let mut settings: serde_json::Value = serde_json::from_str(SETTINGS).unwrap();
    settings["hosts"] = serde_json::json!(["slow-devbox"]);
    launch_with_files(cx, daemon, Some(&settings.to_string()), Some(&file));
    let ws = model(cx);
    assert_eq!(tabs(cx), [1, 2]);
    assert!(ws.windows()[0].parked().iter().any(|p| p.space.is_none()), "the remote tab waits unsorted");
    let far = Others::get(cx, "slow-devbox");
    seed(&far, &["/far"]);
    far.0.events.borrow().as_ref().unwrap().send(DriverEvent::Connected(None, Box::new(far.machine())));
    cx.run_until_parked();
    let ws = model(cx);
    assert!(!ws.has_unsorted());
    let tab = ws.tab_of(SessionId::new(1, 1)).unwrap();
    assert_eq!(ws.windows()[0].space_of_tab(tab), Some(Some(&Space { host: 1, root: None })));
    assert_eq!(on_view(cx), space("/app"), "a host's list does not steal the project on view");
}

#[gpui_kit::test]
fn projects_on_view_come_back_after_a_restart(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_projects(cx, &daemon, SETTINGS);
    press(cx, window, "project-1");
    let before = model(cx);
    let file = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        shell.flush_for_tests();
        std::fs::read_to_string(shell.dirs().windows_state_file()).unwrap()
    });
    // A fresh application has no views or in-memory layout to fall back on.
    let mut restarted = cx.new_app();
    launch_with_files(&mut restarted, daemon, Some(SETTINGS), Some(&file));
    let after = model(&mut restarted);
    assert_eq!(after.windows()[0].space(), space("/api").as_ref());
    assert_eq!(after.windows()[0].root(), before.windows()[0].root());
    assert_eq!(after.windows()[0].parked(), before.windows()[0].parked());
    let mut off = cx.new_app();
    let mut settings: serde_json::Value = serde_json::from_str(SETTINGS).unwrap();
    settings["sidebar"] = serde_json::json!({"workspaces": "off"});
    let daemon = Daemon::default();
    seed(&daemon, &["/app", "/app-fix", "/api", "/elsewhere"]);
    launch_with_files(&mut off, daemon, Some(&settings.to_string()), Some(&file));
    assert_eq!(tabs(&mut off), [1, 2, 3, 4], "off also merges a saved zoned layout at startup");
    assert!(model(&mut off).windows()[0].parked().is_empty());
}

#[gpui_kit::test]
fn two_windows_keep_their_own_project_and_reveal_raises_the_owner(cx: &mut TestAppContext) {
    let first = start_projects(cx, &Daemon::default(), SETTINGS);
    let first_id = model(cx).windows()[0].id;
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let tab = shell.model().tab_of(SessionId::new(0, 3)).unwrap();
            shell.apply(cx, |ws| ws.move_tab(tab, Place::NewWindow { bounds: None })).unwrap();
        })
    });
    cx.run_until_parked();
    let ws = model(cx);
    let second_id = ws.windows()[1].id;
    assert_eq!(ws.windows()[0].space(), space("/app").as_ref());
    assert_eq!(ws.windows()[1].space(), space("/api").as_ref());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.enter_space(second_id, space("/nothing"), cx);
            shell.reveal(SessionId::new(0, 3), first_id, cx);
        })
    });
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.active_window(), second_id);
    assert_eq!(ws.windows()[0].space(), space("/app").as_ref());
    assert_eq!(ws.windows()[1].space(), space("/api").as_ref());
    assert_eq!(VisualTestContext::from_window(first, cx).window_title().as_deref(), Some("app — flof 1"));
    // Explicit placement into another window uses that window's current zone.
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.show_at(SessionId::new(0, 1), Place::Window(second_id), cx);
        })
    });
    cx.run_until_parked();
    let ws = model(cx);
    let moved = ws.tab_of(SessionId::new(0, 1)).unwrap();
    assert_eq!(ws.window(second_id).unwrap().space_of_tab(moved), Some(space("/api").as_ref()));
}

fn set_mode(cx: &mut TestAppContext, mode: &str) {
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.edit_settings(vec![molf_settings::Edit::set(&["sidebar", "workspaces"], mode)], cx);
        })
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn workspaces_off_is_one_tab_set_and_the_setting_can_change_live(cx: &mut TestAppContext) {
    let mut settings: serde_json::Value = serde_json::from_str(SETTINGS).unwrap();
    settings["sidebar"] = serde_json::json!({"workspaces": "off"});
    let window = start_projects(cx, &Daemon::default(), &settings.to_string());
    assert_eq!(tabs(cx), [1, 2, 3, 4]);
    assert_eq!(on_view(cx), None);
    press(cx, window, "session-3");
    assert_eq!(tabs(cx), [1, 2, 3, 4]);
    set_mode(cx, "projects");
    assert_eq!(on_view(cx), space("/api"));
    assert_eq!(tabs(cx), [3]);
    set_mode(cx, "off");
    assert_eq!(tabs(cx), [1, 2, 3, 4]);
    assert_eq!(on_view(cx), None);
    assert!(model(cx).windows()[0].parked().is_empty());
    assert_eq!(VisualTestContext::from_window(window, cx).window_title().as_deref(), Some("flof"));
}

/// W13: a switch of project puts the list in a new group, and the rows
/// stay scrolled where they were: the head just clicked stays under the
/// pointer, by mouse and by key.
#[gpui_kit::test]
fn switching_projects_keeps_the_list_where_it_was_scrolled(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, ScrollWheelEvent, TouchPhase};
    let daemon = Daemon::default();
    let folders: Vec<String> = (0..40).map(|n| format!("/p{n}")).collect();
    let projects: Vec<_> = folders
        .iter()
        .enumerate()
        .map(|(n, path)| serde_json::json!({"name": format!("p{n}"), "path": path}))
        .collect();
    seed(&daemon, &folders.iter().map(String::as_str).collect::<Vec<_>>());
    let windows = serde_json::json!({"version": 1, "layout": legacy()}).to_string();
    let settings = serde_json::json!({ "projects": projects }).to_string();
    launch_with_files(cx, daemon, Some(&settings), Some(&windows));
    let window = cx.windows()[0];
    assert_eq!(on_view(cx), space("/p0"));

    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let rows = vcx.debug_bounds("session-rows").expect("the rows");
    let top = vcx.debug_bounds("project-0").expect("the first head");
    vcx.simulate_mouse_move(rows.center(), None, Modifiers::default());
    vcx.simulate_event(ScrollWheelEvent {
        position: rows.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-600.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
    });
    vcx.run_until_parked();
    let scrolled = vcx.debug_bounds("project-0").unwrap();
    assert!(scrolled.origin.y < top.origin.y, "the list scrolled: {scrolled:?} from {top:?}");
    // The lowest head on screen, below the middle of the list.
    let (head, before) = (1..40)
        .rev()
        .find_map(|n| {
            let bounds = vcx.debug_bounds(leak(format!("project-{n}")))?;
            (rows.contains(&bounds.center()) && bounds.center().y > rows.center().y).then_some((n, bounds))
        })
        .expect("a head in view below the middle");

    press(cx, window, leak(format!("project-{head}")));
    assert_eq!(on_view(cx), space(&format!("/p{head}")));
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let after = vcx.debug_bounds(leak(format!("project-{head}"))).unwrap();
    assert_eq!(after.origin.y, before.origin.y, "the clicked head stays where it was");

    cx.dispatch_action(window, actions::PreviousProject);
    cx.run_until_parked();
    assert_eq!(on_view(cx), space(&format!("/p{}", head - 1)));
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    assert_eq!(vcx.debug_bounds("project-0").unwrap().origin.y, scrolled.origin.y, "and a switch by key");
}
