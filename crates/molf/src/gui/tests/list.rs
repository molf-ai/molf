//! The session list: rows, names, closing, and the list as a
//! tab.

use super::*;

/// Into the list and out again with the keyboard; F2 renames in place and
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

/// A click on a hidden session's row opens it in the active group of
/// this window, and the keyboard goes with it.
#[gpui_kit::test]
fn a_hidden_session_comes_back_from_the_list(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    hide(cx, 2);
    assert_eq!(terminal_tabs(&model(cx), 0), 1);
    press(cx, window, "session-2");
    assert_eq!(order(&model(cx)), vec![1, 2], "back, in the list's order");
    assert!(terminal_focused(window, 2, cx));
}

/// Closing the tab of a session with a program running hides the tab
/// and asks nothing; the session lives on in the list. One at its prompt
/// ends with its tab.
#[gpui_kit::test]
fn closing_a_busy_session_hides_its_tab(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 3, daemon.clone());
    daemon.0.busy.borrow_mut().insert(3);

    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert!(!dialog_open(cx, window), "no question");
    assert_eq!(sessions(cx), vec![1, 2, 3], "the session lives on");
    assert_eq!(order(&model(cx)), vec![1, 2], "and its tab is hidden");
    let last = daemon.0.calls.borrow().last().cloned();
    assert!(matches!(last, Some(Call::Kill { session: molf_proto::SessionId(3), if_idle: true, .. })), "{last:?}");

    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert_eq!(sessions(cx), vec![1, 3], "at its prompt, it ended");
    assert_eq!(order(&model(cx)), vec![1]);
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
    assert_eq!(sessions(cx).len(), 1, "a shell at its prompt, so no question");
}

/// A row dragged above another moves there.
#[gpui_kit::test]
fn a_row_dragged_up_moves_in_the_list(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let third = bounds(cx, window, "session-3").center();
    let first = bounds(cx, window, "session-1");
    drag(cx, window, third, point(first.center().x, first.top() + px(3.)));
    assert_eq!(sessions(cx), vec![3, 1, 2]);
    // Moved in the list, and nowhere else: the list's group takes no tab.
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 1);
    assert!(ws.windows()[0].groups().any(|g| g.only_list()));

    // Let go below the rows, near the bottom edge of the list's group: still
    // the list's, not a split under it.
    let list_group = ws.find_tab(ws.windows()[0].list_tab().unwrap()).unwrap().1;
    let second = bounds(cx, window, "session-2").center();
    let body = bounds(cx, window, ("body", list_group.0));
    drag(cx, window, second, point(body.center().x, body.bottom() - px(10.)));
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 1);
    assert!(ws.windows()[0].groups().any(|g| g.only_list()));
    assert_eq!(sessions(cx), vec![3, 1, 2], "and nothing moved: no line stood anywhere");
}

/// A row dropped on the right edge of a group splits with its session;
/// a hidden one is opened there.
#[gpui_kit::test]
fn a_row_dropped_on_an_edge_splits(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    hide(cx, 2);
    let terminals = body(&model(cx), 0);
    drag_to_right_edge(cx, window, "session-2", terminals);
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 2);
    assert_eq!(ws.windows()[0].active().tabs()[0].session().unwrap(), SessionId::new(0, 2));
}

/// Reset name gives the automatic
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
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(molf_keymap::actions::sessions::ResetName), cx);
    });
    assert_eq!(name(cx), "session 1");
}

/// A session open in another window is shown
/// there — the click makes that window the active one, and moves nothing.
#[gpui_kit::test]
fn a_row_open_elsewhere_raises_that_window(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    let ws = model(cx);
    let (first, second) = (ws.windows()[0].id, ws.windows()[1].id);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.apply(cx, |ws| ws.set_active_window(first).unwrap())));
    cx.run_until_parked();
    press(cx, window, "session-2");
    let ws = model(cx);
    assert_eq!(ws.active_window(), second);
    assert_eq!(ws.find_tab(ws.tab_of(SessionId::new(0, 2)).unwrap()).unwrap().0, second, "not moved");
}

/// The session list is a tab — dragged by its tab to the right edge it
/// stands there, and a terminal dropped on its group joins it.
#[gpui_kit::test]
fn the_list_moves_like_a_tab_and_takes_terminals(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let ws = model(cx);
    let list = ws.windows()[0].list_tab().expect("the first window shows its list");
    drag_to_right_edge(cx, window, ("tab", list.0), body(&ws, 0));
    let ws = model(cx);
    let Node::Split(split) = ws.windows()[0].root() else { panic!("{:#?}", ws.windows()[0].root()) };
    let last = split.children.last().unwrap();
    assert!(matches!(&last.node, Node::Group(g) if g.tabs().iter().any(|t| t.is_list())), "the list went right");

    // A terminal onto the middle of the list's group: a tab beside the list.
    let (_, list_group) = ws.find_tab(list).unwrap();
    drag_onto(cx, window, tab(&ws, 2), ("body", list_group.0));
    let ws = model(cx);
    assert_eq!(ws.find_tab(ws.tab_of(SessionId::new(0, 2)).unwrap()).unwrap().1, list_group);
}

/// A session in another window is brought here from
/// the list, and a window of one terminal puts it back with its button.
#[gpui_kit::test]
fn a_session_is_brought_here_and_a_lone_window_goes_back(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    let ws = model(cx);
    let torn = ws.windows()[1].id;
    assert!(ws.reattach_target(torn).is_some(), "the torn window has somewhere to go back");

    // Its "Bring here" in the first window's list pulls the session back:
    // shown on hover.
    assert!(!has(cx, window, "bring-2"));
    act(cx, window, |window, cx| window.hover("session-2", cx));
    press(cx, window, "bring-2");
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1, "the torn window lost its terminal and closed");
    assert_eq!(terminal_tabs(&ws, 0), 2);
}

/// A question asked in a dialog keeps the keyboard while the layout changes
/// behind it: here the Stop question about a running program, and
/// another session ending — with a tab and without one.
#[gpui_kit::test]
fn a_dialog_keeps_the_keyboard_while_the_layout_changes(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 4, daemon.clone());
    // Session 3 hidden: its tab closed, the session alive.
    hide(cx, 3);
    daemon.0.busy.borrow_mut().insert(1);
    // Into the list, up to the first row, Stop: the daemon refuses, naming
    // the program, and the refusal makes it a question.
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    for _ in 0..3 {
        cx.simulate_keystrokes(window, "up");
    }
    cx.simulate_keystrokes(window, "delete");
    let focus = |cx: &mut TestAppContext| {
        act(cx, window, |window, cx| {
            use gpui_kit::component::WindowExt as _;
            (window.has_active_dialog(cx), window.focused(cx))
        })
    };
    let (open, asked) = focus(cx);
    assert!(open, "the question is asked");
    assert_eq!(sessions(cx).len(), 4, "and nothing is stopped yet");
    let last = daemon.0.calls.borrow().last().cloned();
    assert!(matches!(last, Some(Call::Kill { session: molf_proto::SessionId(1), if_idle: true, .. })), "{last:?}");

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
