//! Tabs, groups, splits and windows: what windowing.md accepts for the
//! layout, and the gestures of the layout spike.

#![allow(
    clippy::float_cmp,
    reason = "each value compared is exact by construction (a table, a file, a literal, an exact division): equality is the claim"
)]

use super::*;

/// Acceptance 1: a tab dragged onto the right edge of its group makes a
/// second group, with the same session in it.
#[gpui_kit::test]
fn a_tab_dragged_to_the_right_edge_makes_a_split(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let ws = model(cx);
    let (tab, body) = (tab_selector(&ws, 3), body_selector(&ws, 0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let body = vcx.debug_bounds(body).expect("the group's body");
    drag(&mut vcx, from, point(body.right() - px(10.), body.center().y));

    let ws = model(cx);
    let Node::Split(split) = ws.windows()[0].root() else { panic!("no split: {:#?}", ws.windows()[0].root()) };
    assert_eq!(split.axis, molf_layout::Axis::Horizontal);
    assert_eq!(ws.windows()[0].active().tabs()[0].session().unwrap(), SessionId::new(0, 3));
}

/// D123: a tab dropped before another takes that row's place in the list,
/// and the strip follows the list.
#[gpui_kit::test]
fn a_tab_dropped_on_another_tab_reorders(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let ws = model(cx);
    let (first, third) = (tab_selector(&ws, 1), tab_selector(&ws, 3));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (from, to) = (center(&mut vcx, third), center(&mut vcx, first));
    drag(&mut vcx, from, to);
    assert_eq!(order(&model(cx)), vec![3, 1, 2]);
    assert_eq!(sessions(cx), vec![3, 1, 2], "the row moved with the tab");
}

/// D123: the strip is the list laid on its side. Across the line a tab
/// changes section — by a drop before a pinned tab, by a keyboard step past
/// a neighbour of the other section, by a drop on the line itself — and a
/// row dropped on a tab lands where the tab is, in the list and the strip.
#[gpui_kit::test]
fn a_tab_crossing_the_line_changes_section(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    pin(cx, 1);
    assert_eq!((pinned(cx), order(&model(cx))), (vec![1], vec![1, 2, 3]));

    // Dropped before the pinned tab: pinned, first.
    let ws = model(cx);
    let (first, third) = (tab_selector(&ws, 1), tab_selector(&ws, 3));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (from, to) = (center(&mut vcx, third), center(&mut vcx, first));
    drag(&mut vcx, from, to);
    assert_eq!((pinned(cx), sessions(cx)), (vec![3, 1], vec![3, 1, 2]));
    assert_eq!(order(&model(cx)), vec![3, 1, 2]);

    // The moved tab is the selected one. A step right passes its pinned
    // neighbour; the next only crosses the line, first of the others; then
    // past the last of them, and the end holds. Back the same way: the
    // line is a step, last of the pinned, then past the pinned neighbour.
    cx.simulate_keystrokes(window, "ctrl-shift-pagedown");
    assert_eq!((pinned(cx), sessions(cx)), (vec![1, 3], vec![1, 3, 2]));
    cx.simulate_keystrokes(window, "ctrl-shift-pagedown");
    assert_eq!((pinned(cx), sessions(cx)), (vec![1], vec![1, 3, 2]));
    cx.simulate_keystrokes(window, "ctrl-shift-pagedown");
    assert_eq!(sessions(cx), vec![1, 2, 3], "past the last unpinned tab");
    cx.simulate_keystrokes(window, "ctrl-shift-pagedown");
    assert_eq!(sessions(cx), vec![1, 2, 3], "and stops at the end");
    cx.simulate_keystrokes(window, "ctrl-shift-pageup");
    assert_eq!((pinned(cx), sessions(cx)), (vec![1], vec![1, 3, 2]));
    cx.simulate_keystrokes(window, "ctrl-shift-pageup");
    assert_eq!((pinned(cx), sessions(cx)), (vec![1, 3], vec![1, 3, 2]));
    cx.simulate_keystrokes(window, "ctrl-shift-pageup");
    assert_eq!((pinned(cx), sessions(cx)), (vec![3, 1], vec![3, 1, 2]));
    assert_eq!(order(&model(cx)), vec![3, 1, 2]);

    // Dropped on the line: pinned, last among the pinned.
    let ws = model(cx);
    let second = tab_selector(&ws, 2);
    let line = leak(format!("line-{}", ws.windows()[0].active_group().0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (from, to) = (center(&mut vcx, second), center(&mut vcx, line));
    drag(&mut vcx, from, to);
    assert_eq!((pinned(cx), sessions(cx)), (vec![3, 1, 2], vec![3, 1, 2]));

    // A row dropped on a tab: where the tab is, in both.
    let ws = model(cx);
    let third = tab_selector(&ws, 3);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (from, to) = (center(&mut vcx, "session-2"), center(&mut vcx, third));
    drag(&mut vcx, from, to);
    assert_eq!(sessions(cx), vec![2, 3, 1]);
    assert_eq!(order(&model(cx)), vec![2, 3, 1]);
    assert_eq!(terminal_groups(&model(cx), 0), 1, "no split on the way");
}

/// Acceptance 6: next round the strip, `alt-3`, moving the tab, the cross
/// hides the tab and the session stays.
#[gpui_kit::test]
fn the_keyboard_walks_moves_and_hides_tabs(cx: &mut TestAppContext) {
    let window = start(cx, 4);
    let selected = |cx: &mut TestAppContext| {
        let ws = model(cx);
        ws.windows()[0].active().selected().unwrap().session().unwrap().id
    };
    assert_eq!(selected(cx), 4);
    cx.simulate_keystrokes(window, "ctrl-pagedown");
    assert_eq!(selected(cx), 1, "round the strip");
    cx.simulate_keystrokes(window, "ctrl-pageup");
    assert_eq!(selected(cx), 4);
    cx.simulate_keystrokes(window, "alt-3");
    assert_eq!(selected(cx), 3);
    cx.simulate_keystrokes(window, "ctrl-shift-pagedown");
    assert_eq!(order(&model(cx)), vec![1, 2, 4, 3]);
    assert_eq!(sessions(cx), vec![1, 2, 4, 3], "the list moved with the tab (D123)");
    cx.simulate_keystrokes(window, "alt-9");
    assert_eq!(selected(cx), 3, "nine is the last tab");

    // Pinned, its tab leads the strip and its button only hides it.
    pin(cx, 2);
    assert_eq!(order(&model(cx)), vec![2, 1, 4, 3]);
    assert_eq!(sessions(cx), vec![2, 1, 4, 3]);
    let ws = model(cx);
    let close = leak(format!("close-{}", ws.tab_of(SessionId::new(0, 2)).unwrap().0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let at = center(&mut vcx, close);
    vcx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(order(&model(cx)), vec![1, 4, 3], "the dash hides the tab");
    assert!(sessions(cx).contains(&2), "and the session lives on");

    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert_eq!(terminal_tabs(&model(cx), 0), 2);
    assert!(!sessions(cx).contains(&3), "an unpinned session at its prompt ends with its tab");
}

/// Acceptance 7: three groups `[[a / b] | c]`; right from the bottom left
/// goes to the right one.
#[gpui_kit::test]
fn focus_moves_by_geometry(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-shift-d");
    let right = model(cx).windows()[0].active_group();
    cx.simulate_keystrokes(window, "ctrl-shift-left");
    cx.simulate_keystrokes(window, "ctrl-shift-e");
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 3);
    let bottom_left = ws.windows()[0].active_group();
    assert_ne!(bottom_left, right);
    cx.simulate_keystrokes(window, "ctrl-shift-right");
    assert_eq!(model(cx).windows()[0].active_group(), right);
}

/// Acceptance 5, the first half: to the pane on the right with no pane there
/// splits; back to the left joins again.
#[gpui_kit::test]
fn moving_a_tab_to_a_pane_by_keyboard(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-alt-right");
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 2);
    assert_eq!(ws.windows()[0].active().tabs()[0].session().unwrap(), SessionId::new(0, 2));
    cx.simulate_keystrokes(window, "ctrl-shift-alt-left");
    assert_eq!(terminal_groups(&model(cx), 0), 1);
}

/// C7, W11: the macOS defaults — `cmd-*` — drive the same actions as the
/// Linux set. Pressed on the test platform, where `cmd` is the platform key
/// on every system, with the macOS map installed in place of the Linux one
/// (`install` starts from scratch). That a Mac hands `cmd-t` to GPUI the
/// owner saw with his own hands (2026-09-26); the rest of the map follows
/// the same path as here.
#[gpui_kit::test]
fn the_macos_defaults_drive_the_same_actions(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.update(|cx| {
        let refused = molf_keymap::install(cx, &molf_keymap::load(molf_platform::Platform::MacOs, None));
        assert!(refused.is_empty(), "{refused:?}");
    });
    cx.simulate_keystrokes(window, "ctrl-shift-t");
    assert_eq!(terminal_tabs(&model(cx), 0), 2, "the Linux chord means nothing with the macOS map");

    cx.simulate_keystrokes(window, "cmd-t");
    assert_eq!(terminal_tabs(&model(cx), 0), 3, "cmd-t: a new terminal");
    cx.simulate_keystrokes(window, "cmd-d");
    let ws = model(cx);
    assert_eq!(terminal_groups(&ws, 0), 2, "cmd-d: a split, with a new terminal in it");
    assert_eq!(terminal_tabs(&ws, 0), 4);
    let right = ws.windows()[0].active_group();
    cx.simulate_keystrokes(window, "cmd-alt-left");
    let left = model(cx).windows()[0].active_group();
    assert_ne!(left, right, "cmd-alt-left: the pane on the left");
    cx.simulate_keystrokes(window, "cmd-alt-right");
    assert_eq!(model(cx).windows()[0].active_group(), right, "cmd-alt-right: back");

    cx.simulate_keystrokes(window, "cmd-alt-left");
    cx.simulate_keystrokes(window, "cmd-2");
    let ws = model(cx);
    let shown = ws.selected_session(ws.windows()[0].id).expect("a terminal in front");
    assert_eq!(order(&ws)[1], shown.id, "cmd-2: the second tab of the group");
    cx.simulate_keystrokes(window, "cmd-w");
    assert_eq!(terminal_tabs(&model(cx), 0), 3, "cmd-w: the tab closed");
    assert!(!sessions(cx).contains(&shown.id), "and the unpinned session at its prompt ended (D115)");
}

/// D159: the zoom keys are edits of `appearance.zoom`, and the window follows
/// the value — the rem of the interface and the font of every terminal. A
/// held key steps from the last press, not from a file not yet written back;
/// `ctrl-0` takes the key out of the file.
#[gpui_kit::test]
fn the_zoom_keys_scale_the_interface_and_the_terminals(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let now = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let shell = shell::shell(cx).read(cx);
            (shell.settings().appearance.zoom.get(), shell.look(cx).font_size)
        })
    };
    let rem = |cx: &mut TestAppContext| {
        gpui_kit::AppContext::update_window(cx, window, |_, window, _| window.rem_size()).unwrap()
    };
    let file = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    assert_eq!(now(cx), (1.0, 13.0));
    assert_eq!(rem(cx), px(16.));

    cx.simulate_keystrokes(window, "ctrl-=");
    assert_eq!(now(cx), (1.1, 13.0 * 1.1));
    assert!(std::fs::read_to_string(&file).unwrap().contains("\"zoom\": 1.1"));
    assert_eq!(rem(cx), px(16. * 1.1), "the interface grows with the terminal");

    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.zoom(shell::config::Zoom::In, cx);
            shell.zoom(shell::config::Zoom::In, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(now(cx).0, 1.5, "two presses before the file came back: two steps");

    cx.simulate_keystrokes(window, "ctrl--");
    assert_eq!(now(cx).0, 1.25);
    cx.simulate_keystrokes(window, "ctrl-0");
    assert_eq!(now(cx), (1.0, 13.0));
    assert!(!std::fs::read_to_string(&file).unwrap().contains("zoom"), "reset leaves no key behind");
    assert_eq!(rem(cx), px(16.));
}

#[gpui_kit::test]
fn a_tab_released_outside_opens_a_window_and_comes_back(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let ws = model(cx);
    let tab = tab_selector(&ws, 2);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let size = vcx.update(|window, _| window.viewport_size());
    drag(&mut vcx, from, point(size.width + px(300.), size.height + px(300.)));

    let ws = model(cx);
    assert_eq!(ws.windows().len(), 2, "a window of its own");
    assert_eq!(cx.windows().len(), 2, "and a GPUI window for it");
    let torn = ws.find_tab(ws.tab_of(SessionId::new(0, 2)).unwrap()).unwrap().0;
    assert_eq!(torn, ws.windows()[1].id);

    // The keyboard brings it back: DetachTab in a window of one tab returns it.
    let handle = cx.update(|cx| shell::shell(cx).read(cx).handle(torn)).unwrap();
    cx.simulate_keystrokes(handle, "ctrl-shift-n");
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(cx.windows().len(), 1, "the emptied GPUI window closed");
    assert_eq!(terminal_tabs(&ws, 0), 2);
}

/// Acceptance 6, the last part: the only terminal of a window can be dragged
/// out, and that moves the window — its session list goes along — rather
/// than leaving one behind with nothing but the list (W25 in the archive).
#[gpui_kit::test]
fn the_last_tab_of_a_window_can_be_dragged_out(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let ws = model(cx);
    let tab = tab_selector(&ws, 1);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let size = vcx.update(|window, _| window.viewport_size());
    drag(&mut vcx, from, point(size.width + px(200.), px(50.)));
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(terminal_tabs(&ws, 0), 1);
    assert!(ws.windows()[0].list_tab().is_some(), "the list went with its window");
    assert_eq!(cx.windows().len(), 1);
}

/// The keyboard is in the terminal of the active tab after a move, not left
/// on the window's root (the archive's focus defects, W11).
#[gpui_kit::test]
fn focus_follows_the_active_tab(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-alt-right");
    cx.run_until_parked();
    let session = model(cx).windows()[0].active().selected().unwrap().session().unwrap();
    let focused = VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(session).unwrap().clone();
        gpui_kit::Focusable::focus_handle(view.read(cx), cx).is_focused(window)
    });
    assert!(focused, "the moved tab has the keyboard");
}

#[gpui_kit::test]
fn escape_cancels_a_drag(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let ws = model(cx);
    let (tab, body) = (tab_selector(&ws, 2), body_selector(&ws, 0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let bounds = vcx.debug_bounds(body).unwrap();
    let to = point(bounds.right() - px(10.), bounds.center().y);
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
    vcx.simulate_mouse_move(point(to.x - px(1.), to.y), Some(MouseButton::Left), Modifiers::default());
    vcx.simulate_keystrokes("escape");
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(terminal_groups(&model(cx), 0), 1, "nothing moved");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).drag().is_none()));
}

/// A border dragged with the mouse moves by the pointer and stops at the
/// minimum width of a group.
#[gpui_kit::test]
fn a_border_follows_the_pointer(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-alt-right");
    let ws = model(cx);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let groups: Vec<_> = ws.windows()[0].groups().map(|g| g.id).collect();
    let left = vcx.debug_bounds(leak(format!("body-{}", groups[0].0))).unwrap();
    let right = vcx.debug_bounds(leak(format!("body-{}", groups[1].0))).unwrap();
    let edge = point((left.right() + right.left()) / 2.0, left.center().y);
    drag(&mut vcx, edge, point(edge.x - px(150.), edge.y));
    let ws = model(cx);
    let Node::Split(split) = ws.windows()[0].root() else { panic!() };
    assert!(split.children[0].ratio < 0.45, "{:?}", split.children.iter().map(|c| c.ratio).collect::<Vec<_>>());
}

/// Tabs with one name are still different tabs: the label was the element's
/// id once, and a drag started on one tab carried another (found live on
/// step 4, where every shell was named after the same folder).
#[gpui_kit::test]
fn tabs_with_one_name_are_told_apart(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    for session in 1..=3 {
        change(cx, session, |info| info.name = "home".into());
    }
    let ws = model(cx);
    let (tab, body) = (tab_selector(&ws, 2), body_selector(&ws, 0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let body = vcx.debug_bounds(body).unwrap();
    drag(&mut vcx, from, point(body.right() - px(10.), body.center().y));
    let ws = model(cx);
    assert_eq!(
        ws.windows()[0].active().tabs()[0].session().unwrap(),
        SessionId::new(0, 2),
        "the tab under the pointer moved"
    );
}

/// Acceptance 8 and W9: closing a window while another is alive hides its
/// tabs — the sessions live on — and the window goes.
#[gpui_kit::test]
fn closing_one_of_two_windows_hides_its_tabs(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 2);
    // What the close button does. `simulate_close` of the test platform
    // cannot outlive a window that removes itself, so the handler's body is
    // called as it is.
    let torn = ws.windows()[1].id;
    cx.update(|cx| crate::gui::window::WindowView::request_close(torn, cx));
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(cx.windows().len(), 1);
    assert_eq!(terminal_tabs(&ws, 0), 1, "the torn tab is hidden");
    assert_eq!(sessions(cx).len(), 2, "and its session lives on");
}

/// Two clicks on the close button of a window that is closing: the second
/// finds the window gone, and that is not the last window being closed.
#[gpui_kit::test]
fn closing_a_window_twice_does_not_quit(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    cx.run_until_parked();
    let torn = model(cx).windows()[1].id;
    cx.update(|cx| {
        crate::gui::window::WindowView::request_close(torn, cx);
        crate::gui::window::WindowView::request_close(torn, cx);
    });
    cx.run_until_parked();
    assert_eq!(model(cx).windows().len(), 1);
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).quitting()), "one window is left, and it stays");
    // The last one does quit.
    let last = model(cx).windows()[0].id;
    cx.update(|cx| crate::gui::window::WindowView::request_close(last, cx));
    cx.run_until_parked();
    assert!(cx.update(|cx| shell::shell(cx).read(cx).quitting()));
}

/// Acceptance 8: the last tab of the only window hidden — the window stays,
/// empty, and keyboard focus is not left on a hidden terminal.
#[gpui_kit::test]
fn hiding_the_last_tab_leaves_the_window_empty(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    pin(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(terminal_tabs(&ws, 0), 0);
    assert_eq!(cx.windows().len(), 1);
    let terminal_focused = VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).unwrap().clone();
        gpui_kit::Focusable::focus_handle(view.read(cx), cx).contains_focused(window, cx)
    });
    assert!(!terminal_focused);
    // D289: the list stays a sidebar beside an empty island, which offers
    // a new terminal, and the window's own buttons stay.
    for selector in ["sidebar", "island-empty", "empty-new-terminal", "open-settings"] {
        assert!(has(cx, window, selector), "{selector}");
    }
    // A new terminal from the empty window lands in it.
    cx.simulate_keystrokes(window, "ctrl-shift-t");
    assert_eq!(terminal_tabs(&model(cx), 0), 1);
    assert!(!has(cx, window, "island-empty"));
    assert!(has(cx, window, "island-foot"), "the island says what is in front");
}
