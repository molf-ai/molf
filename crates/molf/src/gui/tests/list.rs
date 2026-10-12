//! The session list (S2, S3, D115): rows, pins, names, and the list as a tab.

use super::*;

/// S2: into the list and out again with the keyboard; F2 renames in place and
/// Escape gives the keyboard straight back to the terminal.
#[gpui_kit::test]
fn the_list_renames_and_hands_the_keyboard_back(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    assert!(terminal_focused(window, 2, cx));
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    assert!(!terminal_focused(window, 2, cx), "the list has the keyboard");
    cx.simulate_keystrokes(window, "up");
    cx.simulate_keystrokes(window, "f2");
    cx.simulate_input(window, "build");
    cx.simulate_keystrokes(window, "enter");
    let name = cx.update(|cx| shell::shell(cx).read(cx).sessions()[0].1.name.clone());
    assert_eq!(name, "build", "the cursor went up to the first row");
    cx.simulate_keystrokes(window, "escape");
    assert!(terminal_focused(window, 2, cx), "Escape gives the keyboard back at once");
}

/// S2: a click on a hidden session's row opens it in the active group of
/// this window, and the keyboard goes with it.
#[gpui_kit::test]
fn a_hidden_session_comes_back_from_the_list(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    pin(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert_eq!(terminal_tabs(&model(cx), 0), 1);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let row = center(&mut vcx, "session-2");
    vcx.simulate_click(row, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(order(&model(cx)), vec![2, 1], "back, and pinned tabs lead");
    assert!(terminal_focused(window, 2, cx));
}

/// D115: closing the tab of an unpinned session with a program running asks
/// first. Cancel leaves everything, Pin & hide keeps the session out of
/// sight, Stop ends exactly the process asked about.
#[gpui_kit::test]
fn closing_a_busy_session_asks_what_to_do(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 3, daemon.clone());
    for id in [2, 3] {
        daemon.0.busy.borrow_mut().insert(id, "npm run dev".into());
    }
    let dialog = |cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).update(|window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.has_active_dialog(cx)
        })
    };
    let press = |cx: &mut TestAppContext, button: &'static str| {
        let mut vcx = VisualTestContext::from_window(window, cx);
        let at = center(&mut vcx, button);
        vcx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    };

    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert!(dialog(cx), "the question is asked");
    press(cx, "close-cancel");
    assert!(!dialog(cx));
    assert_eq!((sessions(cx).len(), terminal_tabs(&model(cx), 0)), (3, 3), "and nothing happened");

    cx.simulate_keystrokes(window, "ctrl-shift-w");
    press(cx, "close-pin");
    assert_eq!(pinned(cx), vec![3]);
    assert_eq!(sessions(cx), vec![3, 1, 2], "pinned, it heads the list");
    assert_eq!(order(&model(cx)), vec![1, 2], "and its tab is hidden");

    let tab = model(cx).tab_of(SessionId::new(0, 2)).unwrap();
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.close_tab(tab, cx)));
    cx.run_until_parked();
    press(cx, "close-stop");
    assert_eq!(sessions(cx), vec![3, 1]);
    let last = daemon.0.calls.borrow().last().cloned();
    assert!(
        matches!(last, Some(Call::Kill { session: molf_proto::SessionId(2), incarnation: 1, if_idle: false })),
        "{last:?}"
    );
}

/// D115: a row dropped on the empty pinned section is pinned and its tab
/// moves to the front; the command on the active tab unpins it again.
#[gpui_kit::test]
fn a_row_dropped_into_the_pinned_section_is_pinned(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let third = center(&mut vcx, "session-3");
    let target = center(&mut vcx, "pinned-empty");
    drag(&mut vcx, third, target);
    assert_eq!(pinned(cx), vec![3]);
    assert_eq!(sessions(cx), vec![3, 1, 2]);
    // The head of the list is the top edge of its group: pinned, not split.
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 1);
    assert!(ws.windows()[0].groups().any(|g| g.only_list()));
    // The drag left the list's group active; the tabs are in the other.
    let strip = |ws: &molf_layout::Workspace| -> Vec<u64> {
        let group = ws.windows()[0].groups().find(|g| !g.only_list()).unwrap();
        group.tabs().iter().filter_map(|t| t.session()).map(|s| s.id).collect()
    };
    assert_eq!(strip(&model(cx)), vec![3, 1, 2]);

    let tab = model(cx).tab_of(SessionId::new(0, 3)).unwrap();
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| drop(shell.apply(cx, |ws| ws.select(tab)))));
    cx.dispatch_action(window, molf_keymap::actions::sessions::TogglePin);
    cx.run_until_parked();
    assert!(pinned(cx).is_empty());
    assert_eq!(sessions(cx), vec![3, 1, 2], "unpinned, at the head of the others");
}

/// D115: both ways across the boundary by dragging — up onto the head of a
/// pinned section that already has rows, down onto a row and onto the head
/// of the others — and never a split of the layout on the way.
#[gpui_kit::test]
fn rows_dragged_across_the_boundary_pin_and_unpin(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    pin(cx, 1);
    let unsplit = |cx: &mut TestAppContext| {
        let ws = model(cx);
        assert_eq!(terminal_groups(&ws, 0), 1, "no split");
        assert!(ws.windows()[0].groups().any(|g| g.only_list()), "no tab in the list's group");
    };
    let mut vcx = VisualTestContext::from_window(window, cx);

    // Up onto the head of a section that has a row: pinned, last in it.
    let third = center(&mut vcx, "session-3");
    let head = center(&mut vcx, "head-pinned");
    drag(&mut vcx, third, head);
    assert_eq!((pinned(cx), sessions(cx)), (vec![1, 3], vec![1, 3, 2]));
    unsplit(cx);

    // Down onto the upper half of an unpinned row: unpinned, before it.
    let first = center(&mut vcx, "session-1");
    let row = vcx.debug_bounds("session-2").unwrap();
    drag(&mut vcx, first, point(row.center().x, row.top() + px(3.)));
    assert_eq!((pinned(cx), sessions(cx)), (vec![3], vec![3, 1, 2]));
    unsplit(cx);

    // Down onto the head of the others: unpinned, first among them.
    let third = center(&mut vcx, "session-3");
    let head = center(&mut vcx, "head-others");
    drag(&mut vcx, third, head);
    assert_eq!((pinned(cx), sessions(cx)), (vec![], vec![3, 1, 2]));
    unsplit(cx);
}

/// Keys typed into the name field are the field's: Delete removes a
/// character, it does not stop the session under the cursor.
#[gpui_kit::test]
fn delete_in_the_name_field_is_not_stop(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    cx.simulate_keystrokes(window, "f2");
    cx.simulate_keystrokes(window, "delete");
    assert_eq!(sessions(cx).len(), 2);
    cx.simulate_keystrokes(window, "escape");
    // Out of the field, Delete is Stop.
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    cx.simulate_keystrokes(window, "delete");
    assert_eq!(sessions(cx).len(), 1, "no agent there, so no question");
}

/// S2, S3: a row dragged above another moves there.
#[gpui_kit::test]
fn a_row_dragged_up_moves_in_the_list(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let third = center(&mut vcx, "session-3");
    let first = vcx.debug_bounds("session-1").unwrap();
    drag(&mut vcx, third, point(first.center().x, first.top() + px(3.)));
    assert_eq!(sessions(cx), vec![3, 1, 2]);
    // Moved in the list, and nowhere else: the list's group takes no tab.
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 1);
    assert!(ws.windows()[0].groups().any(|g| g.only_list()));

    // Let go below the rows, near the bottom edge of the list's group: still
    // the list's, not a split under it (D115).
    let list_group = ws.find_tab(ws.windows()[0].list_tab().unwrap()).unwrap().1;
    let mut vcx = VisualTestContext::from_window(window, cx);
    let second = center(&mut vcx, "session-2");
    let body = vcx.debug_bounds(leak(format!("body-{}", list_group.0))).unwrap();
    drag(&mut vcx, second, point(body.center().x, body.bottom() - px(10.)));
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 1);
    assert!(ws.windows()[0].groups().any(|g| g.only_list()));
    assert_eq!(sessions(cx), vec![3, 1, 2], "and nothing moved: no line stood anywhere");
}

/// S2: a row dropped on the right edge of a group splits with its session;
/// a hidden one is opened there.
#[gpui_kit::test]
fn a_row_dropped_on_an_edge_splits(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    pin(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    let ws = model(cx);
    let body = body_selector(&ws, 0);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let row = center(&mut vcx, "session-2");
    let body = vcx.debug_bounds(body).unwrap();
    drag(&mut vcx, row, point(body.right() - px(10.), body.center().y));
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 2);
    assert_eq!(ws.windows()[0].active().tabs()[0].session().unwrap(), SessionId::new(0, 2));
}

/// Acceptance 2 of sessions.md, the last part: Reset name gives the automatic
/// name back. The menu dispatches the same command.
#[gpui_kit::test]
fn reset_name_gives_the_folder_back(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    cx.simulate_keystrokes(window, "f2");
    cx.simulate_input(window, "build");
    cx.simulate_keystrokes(window, "enter");
    let name = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).sessions()[0].1.name.clone());
    assert_eq!(name(cx), "build");
    VisualTestContext::from_window(window, cx)
        .update(|window, cx| window.dispatch_action(Box::new(molf_keymap::actions::sessions::ResetName), cx));
    cx.run_until_parked();
    assert_eq!(name(cx), "session 1");
}

/// Acceptance 4 of sessions.md: a session open in another window is shown
/// there — the click makes that window the active one, and moves nothing.
#[gpui_kit::test]
fn a_row_open_elsewhere_raises_that_window(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    let ws = model(cx);
    let (first, second) = (ws.windows()[0].id, ws.windows()[1].id);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.apply(cx, |ws| ws.set_active_window(first).unwrap())));
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window, cx);
    let row = center(&mut vcx, "session-2");
    vcx.simulate_click(row, Modifiers::default());
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.active_window(), second);
    assert_eq!(ws.find_tab(ws.tab_of(SessionId::new(0, 2)).unwrap()).unwrap().0, second, "not moved");
}

/// D84: the session list is a tab — dragged by its tab to the right edge it
/// stands there, and a terminal dropped on its group joins it.
#[gpui_kit::test]
fn the_list_moves_like_a_tab_and_takes_terminals(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let ws = model(cx);
    let list = ws.windows()[0].list_tab().expect("the first window shows its list");
    let list_tab = leak(format!("tab-{}", list.0));
    let body = body_selector(&ws, 0);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, list_tab);
    let body = vcx.debug_bounds(body).unwrap();
    drag(&mut vcx, from, point(body.right() - px(10.), body.center().y));
    let ws = model(cx);
    let Node::Split(split) = ws.windows()[0].root() else { panic!("{:#?}", ws.windows()[0].root()) };
    let last = split.children.last().unwrap();
    assert!(matches!(&last.node, Node::Group(g) if g.tabs().iter().any(|t| t.is_list())), "the list went right");

    // A terminal onto the middle of the list's group: a tab beside the list.
    let (_, list_group) = ws.find_tab(list).unwrap();
    let tab = tab_selector(&ws, 2);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let target = vcx.debug_bounds(leak(format!("body-{}", list_group.0))).unwrap();
    drag(&mut vcx, from, target.center());
    let ws = model(cx);
    assert_eq!(ws.find_tab(ws.tab_of(SessionId::new(0, 2)).unwrap()).unwrap().1, list_group);
}

/// P16, W22 in the archive: a session in another window is brought here from
/// the list, and a window of one terminal puts it back with its button.
#[gpui_kit::test]
fn a_session_is_brought_here_and_a_lone_window_goes_back(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    cx.run_until_parked();
    let ws = model(cx);
    let torn = ws.windows()[1].id;
    assert!(ws.reattach_target(torn).is_some(), "the torn window has somewhere to go back");

    // Its "Bring here" in the first window's list pulls the session back:
    // shown on hover, as in the archive.
    let mut vcx = VisualTestContext::from_window(window, cx);
    let row = center(&mut vcx, "session-2");
    vcx.simulate_mouse_move(row, None, Modifiers::default());
    let bring = center(&mut vcx, "bring-2");
    vcx.simulate_mouse_move(bring, None, Modifiers::default());
    vcx.simulate_click(bring, Modifiers::default());
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1, "the torn window lost its terminal and closed");
    assert_eq!(terminal_tabs(&ws, 0), 2);
}

/// A question asked in a dialog keeps the keyboard while the layout changes
/// behind it: here the Stop question about an agent, and another session
/// ending — with a tab and without one.
#[gpui_kit::test]
fn a_dialog_keeps_the_keyboard_while_the_layout_changes(cx: &mut TestAppContext) {
    let window = start(cx, 4);
    // Session 1 pinned, so that it stays the first row; before the agent
    // arrives, since the stand-in's answer to the pin knows of none.
    pin(cx, 1);
    change(cx, 1, |info| {
        info.agent = Some(molf_proto::AgentInfo {
            name: "claude".into(),
            state: molf_proto::AgentState::Working,
            what: None,
            seen: true,
        })
    });
    // Session 3 hidden: pinned, its tab closed, the session alive.
    pin(cx, 3);
    let close = leak(format!("close-{}", model(cx).tab_of(SessionId::new(0, 3)).unwrap().0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let at = center(&mut vcx, close);
    vcx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    // Into the list, up to the first row, Stop: the agent makes it a question.
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    for _ in 0..3 {
        cx.simulate_keystrokes(window, "up");
    }
    cx.simulate_keystrokes(window, "delete");
    let focus = |cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).update(|window, cx| {
            use gpui_kit::component::WindowExt as _;
            (window.has_active_dialog(cx), window.focused(cx))
        })
    };
    let (open, asked) = focus(cx);
    assert!(open, "the question is asked");
    assert_eq!(sessions(cx).len(), 4, "and nothing is stopped yet");

    for gone in [3, 4] {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                shell.on_update(
                    crate::gui::table::LOCAL,
                    Update::SessionRemoved { session: molf_proto::SessionId(gone) },
                    cx,
                )
            })
        });
        cx.run_until_parked();
        assert_eq!(focus(cx), (true, asked.clone()), "session {gone} ended; the question still has the keyboard");
    }
    assert!(!terminal_focused(window, 2, cx));
}
