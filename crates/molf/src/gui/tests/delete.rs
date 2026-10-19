//! The stop question's other answers — "Don't ask again", "Stop and
//! delete" — and a past conversation deleted for good, with its Undo
//! (D444).

use super::*;

fn claude() -> Option<molf_proto::AgentInfo> {
    Some(molf_proto::AgentInfo {
        name: "claude".into(),
        state: molf_proto::AgentState::Working,
        what: None,
        seen: true,
    })
}

fn conversation(id: &str, cwd: &str) -> molf_proto::Conversation {
    molf_proto::Conversation {
        agent: "claude".into(),
        id: id.into(),
        cwd: molf_proto::WirePath::from(cwd),
        title: format!("talk {id}"),
        modified: 10,
        config_dir: None,
        repo: None,
    }
}

fn settings_text(cx: &mut TestAppContext) -> String {
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    std::fs::read_to_string(path).unwrap_or_default()
}

fn calls(daemon: &Daemon) -> Vec<Call> {
    daemon.0.calls.borrow().clone()
}

/// A window with project "app" at `/app`, against `daemon`, and a terminal
/// in each of `folders` after the one the start opens in `/`.
fn start_in_app(cx: &mut TestAppContext, daemon: Daemon, folders: &[&str]) -> AnyWindowHandle {
    let settings = r#"{ "projects": [ { "name": "app", "path": "/app" } ] }"#;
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

/// D444: "Don't ask again" ticked and Stop pressed writes
/// `terminal.confirm_stop: false`, and the next Stop of an agent goes
/// without a question; the settings' Terminal page brings it back.
#[gpui_kit::test]
fn dont_ask_again_turns_the_stop_question_off(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 3, daemon.clone());
    for id in 1..=3 {
        change(cx, id, |info| info.agent = claude());
    }
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    cx.simulate_keystrokes(window, "delete");
    assert!(dialog_open(cx, window), "an agent lives there: asked");
    assert!(has(cx, window, "stop-delete"), "Claude Code's: its conversation can go with it");
    press(cx, window, "stop-dont-ask");
    press(cx, window, "stop-stop");
    assert!(!dialog_open(cx, window));
    assert_eq!(sessions(cx).len(), 2, "stopped");
    assert!(settings_text(cx).contains("\"confirm_stop\": false"), "{}", settings_text(cx));
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).settings().terminal.confirm_stop));
    let plain = |call: &Call| matches!(call, Call::Kill { if_idle: false, .. });
    assert_eq!(calls(&daemon).iter().filter(|call| plain(call)).count(), 1, "a plain stop");
    assert!(!calls(&daemon).iter().any(|call| matches!(call, Call::DeleteConversation { .. })));

    // Out to the terminal and back: the cursor lands on a row there is.
    cx.simulate_keystrokes(window, "escape");
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    cx.simulate_keystrokes(window, "delete");
    assert!(!dialog_open(cx, window), "not asked again");
    assert_eq!(sessions(cx).len(), 1, "stopped at once");

    let settings = open_settings(cx, window, "nav-terminal");
    // Tall enough that the row is on view, not scrolled below.
    cx.simulate_window_resize(settings, gpui_kit::size(px(1000.), px(2400.)));
    press(cx, settings, "confirm-stop");
    assert!(settings_text(cx).contains("\"confirm_stop\": true"), "{}", settings_text(cx));
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings().terminal.confirm_stop), "asked again");
}

/// D444: Enter in a stop question is Stop, the default button — as in a
/// macOS alert, and as the list's question was before it had buttons of
/// its own: the tab's close question stops the program, the box left
/// alone; Delete then Enter in the list stops the agent's session, and the
/// ticked box goes with it.
#[gpui_kit::test]
fn enter_in_a_stop_question_is_stop(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 3, daemon.clone());
    for id in 1..=3 {
        daemon.0.busy.borrow_mut().insert(id, "claude".into());
        change(cx, id, |info| info.agent = claude());
    }
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert!(dialog_open(cx, window), "the tab's close asks");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
    assert_eq!(sessions(cx).len(), 2, "Enter stopped it");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings().terminal.confirm_close), "the box was not ticked");

    cx.simulate_keystrokes(window, "ctrl-shift-b");
    cx.simulate_keystrokes(window, "delete");
    assert!(dialog_open(cx, window), "an agent lives there: asked");
    press(cx, window, "stop-dont-ask");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
    assert_eq!(sessions(cx).len(), 1, "Delete, Enter: stopped");
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).settings().terminal.confirm_stop), "and asked no more");
    let plain = |call: &Call| matches!(call, Call::Kill { if_idle: false, .. });
    assert_eq!(calls(&daemon).iter().filter(|call| plain(call)).count(), 2, "plain stops");
    assert!(!calls(&daemon).iter().any(|call| matches!(call, Call::DeleteConversation { .. })), "nothing deleted");
}

/// D444: the same box in the tab's close question turns that question off
/// — `terminal.confirm_close` — and the next busy tab closes at once. A
/// program that is not Claude Code has no conversation to delete.
#[gpui_kit::test]
fn dont_ask_again_in_the_close_question_turns_it_off(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 3, daemon.clone());
    for id in [2, 3] {
        daemon.0.busy.borrow_mut().insert(id, "npm run dev".into());
    }
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert!(dialog_open(cx, window));
    assert!(!has(cx, window, "close-delete"), "npm has no conversation");
    press(cx, window, "close-dont-ask");
    press(cx, window, "close-stop");
    assert_eq!(sessions(cx).len(), 2);
    assert!(settings_text(cx).contains("\"confirm_close\": false"), "{}", settings_text(cx));
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    assert!(!dialog_open(cx, window), "not asked again");
    assert_eq!(sessions(cx).len(), 1);
}

/// D444: "Stop and delete" is one call naming the session — only the
/// daemon knows which conversation its agent is in — and the toast's Undo
/// puts the conversation back in the list, under its project.
#[gpui_kit::test]
fn stop_and_delete_takes_the_conversation_and_undo_brings_it_back(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.conversations.borrow_mut() = vec![conversation("c1", "/app")];
    daemon.0.in_session.borrow_mut().insert(2, "c1".into());
    let window = start_in_app(cx, daemon.clone(), &["/app"]);
    change(cx, 2, |info| info.agent = claude());
    assert!(!has(cx, window, "conversation-c1"), "its agent works there (D392)");

    cx.simulate_keystrokes(window, "ctrl-shift-b");
    cx.simulate_keystrokes(window, "delete");
    press(cx, window, "stop-delete");
    assert!(!dialog_open(cx, window));
    let asked = calls(&daemon).into_iter().filter_map(|call| match call {
        Call::DeleteConversation { conversation } => Some(conversation),
        _ => None,
    });
    let session = molf_proto::SessionId(2);
    assert_eq!(asked.collect::<Vec<_>>(), [molf_proto::WhichConversation::Session { session, incarnation: 1 }]);
    assert!(!calls(&daemon).iter().any(|call| matches!(call, Call::Kill { .. })), "the one call stops it too");
    assert_eq!(sessions(cx), [1], "stopped");
    assert!(!has(cx, window, "conversation-c1"), "and its conversation is not offered");
    assert!(has(cx, window, "conversation-undo"));

    press(cx, window, "conversation-undo");
    assert!(
        calls(&daemon).iter().any(|call| matches!(call, Call::RestoreConversation { trashed } if trashed == "1-c1"))
    );
    assert!(has(cx, window, "conversation-c1"), "back under its project");
    // The toast leaves as toasts do, through their exit.
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    assert!(!has(cx, window, "conversation-undo"), "an Undo is pressed once");
}

/// D444: Delete in a conversation's menu takes its line out at once and
/// asks its daemon to delete it; the Undo, offered for fifteen seconds,
/// lists it again. A refusal brings the line back and says why.
#[gpui_kit::test]
fn a_conversation_deleted_from_its_menu_leaves_the_list_until_the_undo(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.conversations.borrow_mut() = vec![conversation("c1", "/app"), conversation("c2", "/app")];
    let window = start_in_app(cx, daemon.clone(), &[]);
    assert!(has(cx, window, "conversation-c1") && has(cx, window, "conversation-c2"));

    // What the line's "Delete" does: the tests cannot open a context menu.
    let delete = |cx: &mut TestAppContext, id: &'static str| {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                shell.delete_conversation(crate::gui::table::LOCAL, &conversation(id, "/app"), cx)
            })
        });
        cx.run_until_parked();
    };
    delete(cx, "c1");
    let asked = calls(&daemon).into_iter().find_map(|call| match call {
        Call::DeleteConversation { conversation } => Some(conversation),
        _ => None,
    });
    let listed = molf_proto::WhichConversation::Listed { agent: "claude".into(), id: "c1".into(), config_dir: None };
    assert_eq!(asked, Some(listed));
    assert!(!has(cx, window, "conversation-c1"), "out of the list");
    assert!(has(cx, window, "conversation-c2"), "and only it");
    press(cx, window, "conversation-undo");
    assert!(has(cx, window, "conversation-c1"), "back");

    delete(cx, "c1");
    assert!(has(cx, window, "conversation-undo"));
    cx.executor().advance_clock(crate::gui::shell::trash::UNDO_FOR + std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(!has(cx, window, "conversation-undo"), "the Undo goes after fifteen seconds");
    assert!(!has(cx, window, "conversation-c1"), "and the conversation stays gone");

    *daemon.0.refuse_delete.borrow_mut() = Some(molf_proto::ConversationFailure::Running);
    delete(cx, "c2");
    assert!(has(cx, window, "conversation-c2"), "refused: back in the list");
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert_eq!(
        said.last().map(String::as_str),
        Some(crate::t!("conversation-delete-running", title = "talk c2").as_str())
    );
}
