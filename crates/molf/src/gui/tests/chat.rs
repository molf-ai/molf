//! Writing to an agent outside its terminal (D291): the field under the
//! terminal sends a whole message as one `Submit`.

use super::*;

fn submitted(daemon: &Daemon) -> Vec<String> {
    daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::Submit { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[gpui_kit::test]
fn the_field_under_a_terminal_sends_a_whole_message(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    assert!(!has(cx, window, "compose"));
    cx.simulate_keystrokes(window, "ctrl-shift-l");
    cx.run_until_parked();
    assert!(has(cx, window, "compose"), "the key opens the field");
    // What the tab answers for the keyboard is the field now.
    assert!(terminal_focused(window, 1, cx), "and the keyboard goes into it");

    cx.simulate_input(window, "fix the build");
    cx.simulate_keystrokes(window, "shift-enter");
    cx.simulate_input(window, "please");
    assert!(submitted(&daemon).is_empty(), "nothing leaves before Enter");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["fix the build\nplease"], "one call with the whole text");

    // An empty field sends nothing.
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon).len(), 1);

    cx.simulate_keystrokes(window, "ctrl-shift-l");
    cx.run_until_parked();
    assert!(!has(cx, window, "compose"), "pressed again, it goes");
    assert!(terminal_focused(window, 1, cx), "and the keyboard is the terminal's again");
}

fn calls_of(daemon: &Daemon, pick: impl Fn(&Call) -> bool) -> usize {
    daemon.0.calls.borrow().iter().filter(|call| pick(call)).count()
}

/// The daemon's news of the chat of session 1, as if it had sent it.
fn chat_update(
    cx: &mut TestAppContext,
    reset: bool,
    first: u64,
    items: Vec<molf_proto::ChatItem>,
    live: molf_proto::ChatLive,
) {
    let update = Update::Chat { session: molf_proto::SessionId(1), reset, first, items, live };
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, update, cx)));
    cx.run_until_parked();
}

fn claude(cx: &mut TestAppContext, state: molf_proto::AgentState) {
    change(cx, 1, |info| {
        info.agent = Some(molf_proto::AgentInfo { name: "claude".into(), state, what: None, seen: true });
    });
}

/// D292: an agent's tab shows its conversation as a chat on a key and
/// back; a message written there goes out whole and shows at once.
#[gpui_kit::test]
fn an_agent_is_shown_as_a_chat_and_written_to_from_it(cx: &mut TestAppContext) {
    use molf_proto::{ChatItem, ChatLive};
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    assert!(!has(cx, window, "mode-switch"), "a shell is no chat");
    claude(cx, molf_proto::AgentState::Present);
    assert!(has(cx, window, "mode-switch"), "an agent's tab offers it");

    cx.simulate_keystrokes(window, "ctrl-shift-j");
    cx.run_until_parked();
    assert!(has(cx, window, "chat"));
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::ChatAttach { .. })), 1);

    chat_update(
        cx,
        true,
        0,
        vec![ChatItem::User { text: "fix it".into() }, ChatItem::Assistant { text: "Done, see `main.rs`.".into() }],
        ChatLive::default(),
    );
    assert!(has(cx, window, "chat-user-0"));
    assert!(has(cx, window, "chat-assistant-1"));

    cx.simulate_input(window, "and the tests");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["and the tests"]);
    assert!(has(cx, window, "chat-pending-1"), "shown at once");
    chat_update(cx, false, 2, vec![ChatItem::User { text: "and the tests".into() }], ChatLive::default());
    assert!(!has(cx, window, "chat-pending-1"), "and replaced by the conversation's own");
    assert!(has(cx, window, "chat-user-2"));

    cx.simulate_keystrokes(window, "ctrl-shift-j");
    cx.run_until_parked();
    assert!(!has(cx, window, "chat"));
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::ChatDetach { .. })), 1);
    assert!(terminal_focused(window, 1, cx));
}

/// A program that asked for the mouse (Claude Code does), as its daemon
/// says it: a whole screen of session 1 with the mouse mode on.
fn mouse_mode(cx: &mut TestAppContext) {
    let delta = molf_proto::ScreenDelta {
        session: molf_proto::SessionId(1),
        incarnation: 0,
        generation: 1,
        cols: Some(80),
        rows_total: Some(24),
        full: true,
        scroll: 0,
        rows: Vec::new(),
        around: Vec::new(),
        cursor: None,
        colours: None,
        scrollback: None,
        history_revision: None,
        mouse: Some(true),
    };
    let update = Update::Screen { delta };
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, update, cx)));
    cx.run_until_parked();
}

/// Mouse events session 1's program was sent.
fn mouse_reports(cx: &mut TestAppContext) -> usize {
    cx.update(|cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).cloned().expect("a view");
        view.read(cx).mouse_reports()
    })
}

/// D310: Terminal | Chat over a screen whose program has the mouse is the
/// switch's to click, not the program's; the screen beside it is still
/// the program's, and a click elsewhere in the window is nothing to it.
#[gpui_kit::test]
fn the_switch_over_a_screen_with_the_mouse_takes_the_click(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    claude(cx, molf_proto::AgentState::Present);
    mouse_mode(cx);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let switch = center(&mut vcx, "mode-chat");
    vcx.simulate_mouse_move(switch, None, Modifiers::default());
    assert_eq!(mouse_reports(cx), 0, "the pointer over the switch is not over the program");

    press(cx, window, "mode-chat");
    assert!(has(cx, window, "chat"), "the click shows the chat");
    assert_eq!(mouse_reports(cx), 0, "and never reaches the program");
    press(cx, window, "mode-terminal");
    assert!(!has(cx, window, "chat"), "and back");
    assert!(terminal_focused(window, 1, cx));
    assert_eq!(mouse_reports(cx), 0);

    // The find bar pushes the switch down rather than lying under it.
    cx.simulate_keystrokes(window, "ctrl-shift-f");
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let bar = vcx.debug_bounds("search-bar").expect("the find bar");
    let switch = vcx.debug_bounds("mode-switch").expect("the switch");
    assert!(switch.top() >= bar.bottom(), "the switch is under the find bar: {switch:?} {bar:?}");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();

    // A click on the screen itself is the program's: a press and a release.
    let mut vcx = VisualTestContext::from_window(window, cx);
    let corner = vcx.debug_bounds("mode-switch").expect("the switch").bottom_left();
    let below = point(corner.x - px(40.), corner.y + px(60.));
    vcx.simulate_click(below, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(mouse_reports(cx), 2);

    // A click outside the terminal is a release it hears and no button of
    // the program's.
    press(cx, window, "island-foot");
    assert_eq!(mouse_reports(cx), 2, "no release without its press");

}

/// D310: the switch takes the click from the pane, and with it what the
/// click would have done there: its group comes forward, so the keyboard
/// stays in the chat it was given.
#[gpui_kit::test]
fn the_switch_of_a_group_behind_brings_it_forward(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    claude(cx, molf_proto::AgentState::Present);
    let left = model(cx).windows()[0].active_group();
    cx.simulate_keystrokes(window, "ctrl-shift-d");
    cx.run_until_parked();
    assert_ne!(model(cx).windows()[0].active_group(), left, "the new group on the right is in front");
    press(cx, window, "mode-chat");
    assert!(has(cx, window, "chat"));
    assert_eq!(model(cx).windows()[0].active_group(), left);
    // The next change of the layout leaves the keyboard where it is.
    change(cx, 1, |info| info.title = "busy".into());
    let in_chat = VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).unwrap().clone();
        gpui_kit::Focusable::focus_handle(view.read(cx), cx).is_focused(window)
    });
    assert!(in_chat, "the chat's field keeps the keyboard");
}

/// D293: a permission question is a card; Allow answers it by name.
#[gpui_kit::test]
fn a_permission_is_answered_from_the_chat(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    claude(cx, molf_proto::AgentState::Waiting);
    cx.simulate_keystrokes(window, "ctrl-shift-j");
    cx.run_until_parked();
    let ask = molf_proto::ChatAsk {
        id: "ask-7".into(),
        tool: "Bash".into(),
        summary: "cargo test".into(),
        detail: Vec::new(),
        answerable: true,
    };
    chat_update(cx, true, 0, Vec::new(), molf_proto::ChatLive { ask: Some(ask), ..Default::default() });
    assert!(has(cx, window, "chat-ask"));
    press(cx, window, "chat-allow");
    let answers: Vec<(String, bool)> = daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::ChatAnswer { ask, allow, .. } => Some((ask.clone(), *allow)),
            _ => None,
        })
        .collect();
    assert_eq!(answers, [("ask-7".to_string(), true)]);
}
