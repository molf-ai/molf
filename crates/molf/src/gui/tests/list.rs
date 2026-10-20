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
    {
        let mut vcx = VisualTestContext::from_window(window, cx);
        vcx.run_until_parked();
        let row = vcx.debug_bounds("session-1").unwrap();
        let field = vcx.debug_bounds("session-rename-1").expect("the name's field");
        assert_eq!(row.size.height, px(crate::gui::look::ROW_HEIGHT), "the row stays one line (D433)");
        assert!(field.top() >= row.top() && field.bottom() <= row.bottom(), "the field fits it: {field:?}");
    }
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

/// D433: a hidden agent's row is one line, dimmed, its whereabouts in its
/// tooltip; it keeps its name beside its age, and Stop stays inside a
/// 190–200 pt row on hover, which moves nothing.
#[gpui_kit::test]
fn a_hidden_agent_keeps_its_name_and_stop_inside_a_narrow_row(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    change(cx, 2, |info| {
        info.name = "agent-run-task".into();
        info.agent = Some(molf_proto::AgentInfo {
            background: 0,
            name: "claude".into(),
            state: molf_proto::AgentState::Working,
            what: None,
            seen: true,
        });
    });
    pin(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    cx.simulate_window_resize(window, gpui_kit::size(px(900.), px(700.)));
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let row = vcx.debug_bounds("session-2").unwrap();
    let name = vcx.debug_bounds("session-name-2").unwrap();
    let age = vcx.debug_bounds("session-age-2").expect("its age");
    assert!(row.size.width >= px(180.) && row.size.width <= px(200.), "{row:?}");
    assert_eq!(row.size.height, px(crate::gui::look::ROW_HEIGHT), "one line");
    assert!(name.size.width >= px(90.), "more than three letters beside the age: {name:?}");
    assert!(age.left() >= name.right() && age.right() <= row.right(), "the age after it: {age:?}");
    assert!(vcx.debug_bounds("session-dimmed-2").is_some(), "open nowhere: dimmed");
    vcx.simulate_mouse_move(row.center(), None, Modifiers::default());
    vcx.run_until_parked();
    let stop = vcx.debug_bounds("stop-2").unwrap();
    assert!(stop.left() >= row.left() && stop.right() <= row.right(), "the entire button: {stop:?}");
    assert!(stop.top() >= row.top() && stop.bottom() <= row.bottom(), "on the one line: {stop:?}");
    assert_eq!(vcx.debug_bounds("session-name-2"), Some(name), "hover moves no text");
    assert_eq!(vcx.debug_bounds("session-2"), Some(row), "nor the row");
    vcx.executor().advance_clock(std::time::Duration::from_secs(1));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("session-tip-facts-2").is_some(), "where it is: in the tooltip");
    assert_eq!(vcx.debug_bounds("session-2"), Some(row), "the tooltip moves nothing either");
}

/// D433: a row shows each of its ports whole or not at all — one cut
/// through its number, "5173" as "51", reads as another port — lowest
/// first, clear of its age, and gets them back as it widens.
#[gpui_kit::test]
fn a_narrow_row_shows_its_ports_whole(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    change(cx, 2, |info| info.ports = Some(Box::new(vec![3000, 5173, 8080])));
    let shown_at = |width: f32, cx: &mut TestAppContext| {
        cx.simulate_window_resize(window, gpui_kit::size(px(width), px(700.)));
        let mut vcx = VisualTestContext::from_window(window, cx);
        vcx.run_until_parked();
        let row = vcx.debug_bounds("session-2").unwrap();
        let line = vcx.debug_bounds("session-ports-2").expect("the ports' line");
        let age = vcx.debug_bounds("session-age-2").expect("the age");
        assert!(line.right() <= age.left(), "the ports before the age: {line:?}, {age:?}");
        let mut shown = 0;
        for (at, chip) in ["port-2-3000", "port-2-5173", "port-2-8080"].into_iter().enumerate() {
            let chip = vcx.debug_bounds(chip).unwrap();
            if chip.top() < line.bottom() {
                assert_eq!(shown, at, "the lowest ports first");
                assert!(chip.left() >= line.left() && chip.right() <= line.right(), "whole: {chip:?} in {line:?}");
                assert!(chip.top() >= row.top() && chip.bottom() <= row.bottom(), "on the row's line: {chip:?}");
                shown += 1;
            }
        }
        shown
    };
    let narrow = shown_at(900., cx);
    let wide = shown_at(2400., cx);
    assert!(narrow < 3 && wide == 3, "{narrow} of three in a narrow row, then {wide}");
}

/// D433: the row's tooltip says what its one line has no room for — the
/// folder, and the start of what the agent last said, wrapped at the
/// tooltip's width — and nothing more for a session here, on this machine.
#[gpui_kit::test]
fn a_row_s_tooltip_says_its_folder_and_what_the_agent_last_said(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    change(cx, 2, |info| {
        info.agent = Some(molf_proto::AgentInfo {
            background: 0,
            name: "claude".into(),
            state: molf_proto::AgentState::Done,
            what: None,
            seen: true,
        });
        info.last_reply = Some(format!("All the tests pass. {}", "Nothing else changed here. ".repeat(12)));
    });
    let mut vcx = VisualTestContext::from_window(window, cx);
    let row = center(&mut vcx, "session-2");
    assert!(vcx.debug_bounds("session-tip-card-2").is_none(), "nothing before the pointer comes");
    vcx.simulate_mouse_move(row, None, Modifiers::default());
    vcx.executor().advance_clock(std::time::Duration::from_secs(1));
    vcx.run_until_parked();
    let card = vcx.debug_bounds("session-tip-card-2").expect("the tooltip under the pointer");
    assert!(vcx.debug_bounds("session-tip-folder-2").is_some(), "the folder");
    assert!(vcx.debug_bounds("session-tip-facts-2").is_none(), "here, on this machine: nothing to add");
    let reply = vcx.debug_bounds("session-tip-reply-2").expect("what the agent last said");
    assert!(reply.size.width > px(200.) && reply.right() <= card.right(), "lines, not a word each: {reply:?}");
}

/// D433: an agent waiting for the person says so where its age would be,
/// in the colour of it, on the row's one line; once it works again the age
/// is back.
#[gpui_kit::test]
fn needs_you_takes_the_place_of_the_age(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let agent =
        |state| Some(molf_proto::AgentInfo { background: 0, name: "claude".into(), state, what: None, seen: false });
    assert!(has(cx, window, "session-age-1"));
    change(cx, 1, |info| info.agent = agent(molf_proto::AgentState::Waiting));
    assert!(!has(cx, window, "session-age-1"), "the age gives its place");
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let row = vcx.debug_bounds("session-1").unwrap();
    let needs = vcx.debug_bounds("session-needs-you-1").expect("needs you, said");
    assert!(needs.top() >= row.top() && needs.bottom() <= row.bottom() && needs.right() <= row.right(), "{needs:?}");
    assert_eq!(row.size.height, px(crate::gui::look::ROW_HEIGHT), "still one line");
    change(cx, 1, |info| info.agent = agent(molf_proto::AgentState::Working));
    assert!(has(cx, window, "session-age-1") && !has(cx, window, "session-needs-you-1"));
}

/// D115: closing the tab of an unpinned session with a program running asks
/// first. Cancel leaves everything, Stop ends exactly the process asked
/// about; "Pin & hide" is gone with Pinned (D314).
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
    assert!(dialog(cx));
    assert!(!has(cx, window, "close-pin"), "nothing to pin with");
    press(cx, "close-cancel");

    let tab = model(cx).tab_of(SessionId::new(0, 2)).unwrap();
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.close_tab(tab, cx)));
    cx.run_until_parked();
    press(cx, "close-stop");
    assert_eq!(sessions(cx), vec![1, 3]);
    assert!(pinned(cx).is_empty());
    let last = daemon.0.calls.borrow().last().cloned();
    assert!(
        matches!(last, Some(Call::Kill { session: molf_proto::SessionId(2), incarnation: 1, if_idle: false })),
        "{last:?}"
    );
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
            background: 0,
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

/// D455: seeing a finished turn must not hide its still-running shells.
#[gpui_kit::test]
fn a_done_agent_keeps_a_loader_and_its_background_tooltip(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    change(cx, 2, |info| {
        info.agent = Some(molf_proto::AgentInfo {
            name: "claude".into(),
            state: molf_proto::AgentState::Done,
            background: 2,
            what: None,
            seen: true,
        });
    });
    let tab = model(cx).windows()[0].tabs().find(|tab| tab.session() == Some(SessionId::new(0, 2))).unwrap().id;
    let tab_background = leak(format!("tab-glyph-{}-background", tab.0));
    assert!(has(cx, window, "row-glyph-2-background"));
    assert!(has(cx, window, tab_background));
    assert!(has(cx, window, "other-0-activity-working"));
    assert!(!has(cx, window, "other-0-activity-done"));
    let status = cx.update(|cx| {
        crate::gui::look::background_status(shell::shell(cx).read(cx).session(SessionId::new(0, 2)).unwrap())
    });
    assert_eq!(status.as_deref(), Some("Done · 2 background shells running"));
    let before = {
        let mut vcx = VisualTestContext::from_window(window, cx);
        let row = center(&mut vcx, "session-2");
        let bounds = vcx.debug_bounds("session-glyph-2").unwrap();
        vcx.simulate_mouse_move(row, None, Modifiers::default());
        vcx.executor().advance_clock(std::time::Duration::from_secs(1));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("session-tip-status-2").is_some());
        bounds
    };
    change(cx, 2, |info| info.agent.as_mut().unwrap().background = 0);
    assert!(!has(cx, window, "row-glyph-2-background"));
    assert!(!has(cx, window, tab_background));
    assert!(has(cx, window, "row-glyph-2-plain"));
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    assert_eq!(vcx.debug_bounds("session-glyph-2"), Some(before), "no layout jump");
}
