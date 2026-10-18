//! Writing to an agent outside its terminal (D290): the field under the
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

/// D291: an agent's tab shows its conversation as a chat on a key and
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

/// D292: a permission question is a card; Allow answers it by name.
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
