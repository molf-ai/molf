//! Part 3 of the spike: the same gestures on GPUI's test platform — does it
//! express drag, the keyboard and several windows well enough for layer 2?

use gpui::{AnyWindowHandle, Modifiers, MouseButton, Point, TestAppContext, VisualTestContext, point, px};
use molf_layout::Node;

use crate::shell::{self, Shell};

fn start(cx: &mut TestAppContext, tabs: usize) -> AnyWindowHandle {
    cx.update(|cx| {
        crate::view::bind_keys(cx);
        Shell::start(tabs, false, cx);
    });
    cx.run_until_parked();
    let windows = cx.windows();
    assert_eq!(windows.len(), 1);
    windows[0]
}

fn model(cx: &mut TestAppContext) -> molf_layout::Workspace {
    cx.update(|cx| shell::shell(cx).read(cx).model.clone())
}

fn center(cx: &mut VisualTestContext, selector: &'static str) -> Point<gpui::Pixels> {
    cx.run_until_parked();
    let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
    bounds.center()
}

/// Press on `from`, move through a few points to `to`, release there.
fn drag(cx: &mut VisualTestContext, from: Point<gpui::Pixels>, to: Point<gpui::Pixels>) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    for i in 1..=5 {
        let t = i as f32 / 5.0;
        let p = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        cx.simulate_mouse_move(p, Some(MouseButton::Left), Modifiers::default());
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

fn tab_selector(ws: &molf_layout::Workspace, session: u64) -> &'static str {
    let tab = ws.tab_of(molf_layout::SessionId(session)).expect("the session has a tab");
    Box::leak(format!("tab-{}", tab.0).into_boxed_str())
}

fn body_selector(ws: &molf_layout::Workspace, window: usize) -> &'static str {
    let group = ws.windows()[window].active_group();
    Box::leak(format!("body-{}", group.0).into_boxed_str())
}

#[gpui::test]
fn a_tab_dragged_to_the_right_edge_makes_a_split(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let ws = model(cx);
    let (tab, body) = (tab_selector(&ws, 3), body_selector(&ws, 0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let body = vcx.debug_bounds(body).expect("the group's body");
    let to = point(body.right() - px(10.), body.center().y);
    drag(&mut vcx, from, to);

    let ws = model(cx);
    let Node::Split(split) = ws.windows()[0].root() else { panic!("no split: {:#?}", ws.windows()[0].root()) };
    assert_eq!(split.axis, molf_layout::Axis::Horizontal);
    assert_eq!(ws.windows()[0].active().tabs()[0].session().unwrap(), molf_layout::SessionId(3));
}

#[gpui::test]
fn a_tab_dropped_on_another_tab_reorders(cx: &mut TestAppContext) {
    let window = start(cx, 3);
    let ws = model(cx);
    let (first, third) = (tab_selector(&ws, 1), tab_selector(&ws, 3));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, third);
    let to = center(&mut vcx, first);
    drag(&mut vcx, from, to);
    let ws = model(cx);
    let order: Vec<u64> = ws.windows()[0].active().tabs().iter().filter_map(|t| t.session()).map(|s| s.0).collect();
    assert_eq!(order, vec![3, 1, 2]);
}

#[gpui::test]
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
    let torn = ws.find_tab(ws.tab_of(molf_layout::SessionId(2)).unwrap()).unwrap().0;
    assert_eq!(torn, ws.windows()[1].id);

    // The keyboard brings it back: DetachTab in a window of one tab returns it.
    let handle = cx.update(|cx| shell::shell(cx).read(cx).handle(torn)).unwrap();
    cx.simulate_keystrokes(handle.into(), "ctrl-shift-n");
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(cx.windows().len(), 1, "the emptied GPUI window closed");
    assert_eq!(ws.windows()[0].tabs().count(), 2);
}

#[gpui::test]
fn the_keyboard_splits_walks_and_moves(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-shift-d");
    cx.simulate_keystrokes(window, "ctrl-shift-e");
    let ws = model(cx);
    assert_eq!(ws.windows()[0].groups().count(), 3);
    let bottom_right = ws.windows()[0].active_group();

    cx.simulate_keystrokes(window, "ctrl-shift-left");
    let ws = model(cx);
    let left = ws.windows()[0].active_group();
    assert_ne!(left, bottom_right);
    cx.simulate_keystrokes(window, "ctrl-shift-right");
    assert_ne!(model(cx).windows()[0].active_group(), left);

    // Two tabs in one group, then the selected one walks to the pane on the
    // left.
    cx.simulate_keystrokes(window, "ctrl-shift-t");
    cx.simulate_keystrokes(window, "ctrl-shift-alt-left");
    let ws = model(cx);
    assert_eq!(ws.windows()[0].group(left).unwrap().tabs().len(), 2);

    cx.simulate_keystrokes(window, "alt-1");
    assert_eq!(model(cx).windows()[0].active().selected_index(), 0);
    cx.simulate_keystrokes(window, "ctrl-pagedown");
    assert_eq!(model(cx).windows()[0].active().selected_index(), 1);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert_eq!(model(cx).windows()[0].group(left).unwrap().tabs().len(), 1);
}

/// The keyboard is in the terminal of the active tab after a move, not left
/// on the window's root (the archive's focus defects, W11).
#[gpui::test]
fn focus_follows_the_active_tab(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-alt-right");
    cx.run_until_parked();
    let ws = model(cx);
    let session = ws.windows()[0].active().selected().unwrap().session().unwrap();
    let focused = VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(session).unwrap().clone();
        gpui::Focusable::focus_handle(view.read(cx), cx).is_focused(window)
    });
    assert!(focused, "the moved tab has the keyboard");
}

#[gpui::test]
fn escape_cancels_a_drag(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let ws = model(cx);
    let tab = tab_selector(&ws, 2);
    let body = body_selector(&ws, 0);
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
    let after = model(cx);
    assert_eq!(after.windows()[0].groups().count(), 1, "nothing moved");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).drag.is_none()));
}

/// Released over another of our windows: the tab joins its active group, and
/// the window it left, now empty, closes. The target is found by arithmetic
/// over window bounds, which the test platform reports as it was asked.
#[gpui::test]
fn a_tab_released_over_another_window_moves_there(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let ws = model(cx);
    let tab = tab_selector(&ws, 2);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let from = center(&mut vcx, tab);
    let size = vcx.update(|window, _| window.viewport_size());
    drag(&mut vcx, from, point(size.width + px(300.), size.height + px(300.)));
    let ws = model(cx);
    let (first, second) = (ws.windows()[0].id, ws.windows()[1].id);
    let handles = cx.update(|cx| {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        (shell.handle(first).unwrap(), shell.handle(second).unwrap())
    });
    let bounds = |handle: gpui::WindowHandle<crate::view::WindowView>, cx: &mut TestAppContext| {
        VisualTestContext::from_window(handle.into(), cx).update(|window, _| window.bounds())
    };
    let (b1, b2) = (bounds(handles.0, cx), bounds(handles.1, cx));
    assert!(!b1.intersects(&b2), "the test platform keeps windows apart: {b1:?} {b2:?}");

    let ws = model(cx);
    let torn_tab = tab_selector(&ws, 2);
    let mut vcx = VisualTestContext::from_window(handles.1.into(), cx);
    let from = center(&mut vcx, torn_tab);
    // A point inside the first window, in the second window's coordinates.
    let target = b1.center() - b2.origin;
    drag(&mut vcx, from, point(target.x, target.y));

    let ws = model(cx);
    assert_eq!(ws.windows().len(), 1);
    assert_eq!(ws.windows()[0].id, first);
    assert_eq!(ws.windows()[0].tabs().count(), 2);
    assert_eq!(cx.windows().len(), 1);
}
