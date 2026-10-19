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
        vec![
            ChatItem::User { text: "fix it".into(), images: 0 },
            ChatItem::Assistant { text: "Done, see `main.rs`.".into() },
        ],
        ChatLive::default(),
    );
    assert!(has(cx, window, "chat-user-0"));
    assert!(has(cx, window, "chat-assistant-1"));
    assert!(has(cx, window, "chat-menu-0") && has(cx, window, "chat-menu-1"));

    cx.simulate_input(window, "and the tests");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["and the tests"]);
    assert!(has(cx, window, "chat-pending-1"), "shown at once");
    chat_update(cx, false, 2, vec![ChatItem::User { text: "and the tests".into(), images: 0 }], ChatLive::default());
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

/// The chat of session 1, shown, with a conversation the daemon sent.
fn chat_shown(cx: &mut TestAppContext, state: molf_proto::AgentState) -> (Daemon, AnyWindowHandle) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    claude(cx, state);
    cx.simulate_keystrokes(window, "ctrl-shift-j");
    cx.run_until_parked();
    (daemon, window)
}

fn note(note: molf_proto::NoteKind, text: &str, detail: &str) -> molf_proto::ChatItem {
    molf_proto::ChatItem::Note { note, text: text.into(), detail: detail.into() }
}

/// D360: what Claude Code says in the person's name is never their bubble:
/// a background task back is a quiet line that opens, a command a pill, a
/// command's output its first line.
#[gpui_kit::test]
fn what_the_cli_says_for_the_person_is_no_bubble_of_theirs(cx: &mut TestAppContext) {
    use molf_proto::{ChatItem, ChatLive, NoteKind};
    let (_, window) = chat_shown(cx, molf_proto::AgentState::Present);
    chat_update(
        cx,
        true,
        0,
        vec![
            ChatItem::User { text: "run the tests in the background".into(), images: 0 },
            note(NoteKind::TaskDone, "Background command \"cargo test\" completed (exit code 0)", "42 passed"),
            note(NoteKind::Command, "/model sonnet", ""),
            note(NoteKind::Output, "Set model to sonnet\nfor this session", ""),
            note(NoteKind::Notice, "Opus is overloaded: this turn used Sonnet.", ""),
            ChatItem::User { text: "[Image #1] what is wrong".into(), images: 1 },
        ],
        ChatLive::default(),
    );
    assert!(has(cx, window, "chat-user-0"));
    for (bubble, row) in [
        ("chat-user-1", "chat-notice-1"),
        ("chat-user-2", "chat-command-2"),
        ("chat-user-3", "chat-output-3"),
        ("chat-user-4", "chat-notice-4"),
    ] {
        assert!(!has(cx, window, leak(bubble.into())), "{bubble}");
        assert!(has(cx, window, leak(row.into())), "{row}");
    }
    assert!(has(cx, window, "chat-user-5") && has(cx, window, "chat-image-tile-5-1"), "a picture's tile");
    assert!(has(cx, window, "chat-menu-0") && has(cx, window, "chat-menu-5"), "messages keep their menus");
    assert!(!has(cx, window, "chat-menu-2"), "a command notice is not a message to publish");

    // The task opens for its result, the output for the rest of it.
    let mut vcx = VisualTestContext::from_window(window, cx);
    let closed = vcx.debug_bounds("chat-notice-1").unwrap().size.height;
    press(cx, window, "chat-output-3");
    press(cx, window, "chat-notice-1");
    let mut vcx = VisualTestContext::from_window(window, cx);
    let row = vcx.debug_bounds("chat-notice-1").unwrap();
    let output = vcx.debug_bounds("chat-output-3").unwrap();
    assert!(output.size.height > row.size.height, "the output's two lines: {output:?}");
    assert_eq!(row.size.height, closed, "the line itself stays one line; its result opens under it");
}

/// D361, D405: publishing a message keeps its image markers; an agent's
/// answer keeps its Markdown. Both menus use the session's fake daemon.
#[gpui_kit::test]
fn messages_with_pictures_and_agent_answers_can_be_published(cx: &mut TestAppContext) {
    use molf_proto::{AgentState, ChatItem, ChatLive, IntegrationInfo, PASTEDEV, PasteKind, PasteSource};
    let daemon = Daemon::default();
    *daemon.0.pastedev.borrow_mut() = Some(IntegrationInfo {
        id: PASTEDEV.into(),
        connected: true,
        account: Some("tester".into()),
        base_url: Some("http://127.0.0.1:1".into()),
        unverified: false,
        problem: None,
    });
    let window = start_with(cx, 1, daemon.clone());
    claude(cx, AgentState::Present);
    cx.simulate_keystrokes(window, "ctrl-shift-j");
    cx.run_until_parked();
    let question = "look at [Image #1]";
    let answer = "The fix is in `main.rs`.";
    chat_update(
        cx,
        true,
        0,
        vec![ChatItem::User { text: question.into(), images: 1 }, ChatItem::Assistant { text: answer.into() }],
        ChatLive::default(),
    );
    assert!(has(cx, window, "chat-image-tile-0-1"));
    for menu in ["chat-menu-0", "chat-menu-1"] {
        press(cx, window, menu);
        cx.simulate_keystrokes(window, "down down enter");
        cx.run_until_parked();
    }
    let published: Vec<_> = daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::PublishPaste { source, kind, .. } => Some((source.clone(), *kind)),
            _ => None,
        })
        .collect();
    assert_eq!(
        published,
        [
            (PasteSource::Text { content: question.into() }, None),
            (PasteSource::Text { content: answer.into() }, Some(PasteKind::Markdown)),
        ]
    );
    let clipboard = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(clipboard.as_deref(), Some("http://127.0.0.1:1/c/abc"));
}

/// The composer's commands, as the daemon was asked to type them.
fn submitted_commands(daemon: &Daemon) -> Vec<String> {
    submitted(daemon).into_iter().filter(|text| text.starts_with('/')).collect()
}

/// D362: the model menu types `/model <alias>` for the person — at once at
/// the prompt; held while a turn runs and typed when it ends. No bubble.
#[gpui_kit::test]
fn a_model_from_the_menu_is_typed_now_or_when_the_turn_ends(cx: &mut TestAppContext) {
    use molf_proto::{AgentState, ChatLive};
    let (daemon, window) = chat_shown(cx, AgentState::Present);
    let live =
        ChatLive { model: Some("claude-opus-5-5".into()), model_name: Some("Opus 5.5".into()), ..Default::default() };
    chat_update(cx, true, 0, Vec::new(), live);
    press(cx, window, "chat-model-pill");
    press(cx, window, "chat-model-sonnet");
    assert_eq!(submitted_commands(&daemon), ["/model sonnet"]);
    assert!(!has(cx, window, "chat-pending-1"), "a command of the toolbar's has no bubble");

    claude(cx, AgentState::Working);
    press(cx, window, "chat-model-pill");
    press(cx, window, "chat-model-haiku");
    assert_eq!(submitted_commands(&daemon), ["/model sonnet"], "held while the turn runs");
    claude(cx, AgentState::Waiting);
    assert_eq!(submitted_commands(&daemon).len(), 1, "and while it asks");
    claude(cx, AgentState::Done);
    assert_eq!(submitted_commands(&daemon), ["/model sonnet", "/model haiku"], "typed when it ended");
}

/// D362: the effort menu types `/effort <level>`; the pill says what the
/// agent's hooks said.
#[gpui_kit::test]
fn an_effort_from_the_menu_is_typed_and_the_pill_says_the_agents(cx: &mut TestAppContext) {
    use molf_proto::{AgentState, ChatLive};
    let (daemon, window) = chat_shown(cx, AgentState::Done);
    chat_update(cx, true, 0, Vec::new(), ChatLive { effort: Some("medium".into()), ..Default::default() });
    let pill = |cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx).debug_bounds("chat-effort-pill").expect("the effort pill")
    };
    let before = pill(cx);
    press(cx, window, "chat-effort-pill");
    press(cx, window, "chat-effort-xhigh");
    assert_eq!(submitted_commands(&daemon), ["/effort xhigh"]);
    // "Extra high" is wider than "Medium": the pill says the choice at once.
    assert!(pill(cx).size.width > before.size.width, "{:?} -> {:?}", before, pill(cx));
    chat_update(cx, false, 0, Vec::new(), ChatLive { effort: Some("xhigh".into()), ..Default::default() });
    assert!(pill(cx).size.width > before.size.width, "and the agent's word after");
}

/// D363: the send button is off with nothing to send, and sends the text.
#[gpui_kit::test]
fn the_send_button_sends_only_text(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    chat_update(cx, true, 0, Vec::new(), molf_proto::ChatLive::default());
    press(cx, window, "chat-send");
    assert!(submitted(&daemon).is_empty(), "an empty box sends nothing");
    cx.simulate_input(window, "hello");
    cx.run_until_parked();
    press(cx, window, "chat-send");
    assert_eq!(submitted(&daemon), ["hello"]);
    assert!(has(cx, window, "chat-pending-1"));
}

/// D363: "…" types the agent's own commands, and only at its prompt.
#[gpui_kit::test]
fn the_more_menu_compacts_at_the_prompt(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    chat_update(cx, true, 0, Vec::new(), molf_proto::ChatLive::default());
    assert!(has(cx, window, "chat-more"));
    press(cx, window, "chat-more");
    cx.simulate_keystrokes(window, "down enter");
    cx.run_until_parked();
    assert_eq!(submitted_commands(&daemon), ["/compact"]);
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

/// The messages the daemon was asked to type, with their files.
fn submitted_with(daemon: &Daemon) -> Vec<(String, Vec<molf_proto::Attachment>)> {
    daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::Submit { text, attachments, .. } => Some((text.clone(), attachments.clone())),
            _ => None,
        })
        .collect()
}

/// A picture on the clipboard, pasted into the chat's composer (⌘V).
fn paste_picture(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(3, 2).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let picture = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png.into_inner());
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&picture));
    cx.dispatch_action(window, gpui_kit::component::input::Paste);
    cx.run_until_parked();
}

fn uploads(daemon: &Daemon) -> usize {
    calls_of(daemon, |call| matches!(call, Call::Upload(_)))
}

/// D361, D365: a pasted picture is a tile over the text and an `[Image #1]`
/// where the cursor was; it is on the daemon's host before the message
/// goes, and the message is typed with the file pasted where the token
/// stood. Its bubble shows the picture, and still does once the
/// conversation has the message under the agent's own number.
#[gpui_kit::test]
fn a_pasted_picture_is_a_tile_and_goes_where_it_stood(cx: &mut TestAppContext) {
    use molf_proto::{ChatItem, ChatLive};
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    chat_update(cx, true, 0, Vec::new(), ChatLive::default());
    cx.simulate_input(window, "look at ");
    paste_picture(cx, window);
    assert!(has(cx, window, "chat-picture-1"), "a tile over the text");
    assert_eq!(uploads(&daemon), 1, "on its way at once");
    cx.simulate_input(window, "please");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();

    let sent = submitted_with(&daemon);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let (text, attachments) = &sent[0];
    assert_eq!(text, "look at  please", "the token is out of the text");
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].at, 8, "and its file goes where it stood");
    assert!(attachments[0].path.display().starts_with("/r/uploads/1/"), "{:?}", attachments[0].path);
    assert!(!has(cx, window, "chat-picture-1"), "the composer is empty again");
    assert!(has(cx, window, "chat-pending-1") && has(cx, window, "chat-pending-picture-1-1"), "shown at once");

    let back = ChatItem::User { text: "look at [Image #3] please".into(), images: 1 };
    chat_update(cx, false, 0, vec![back], ChatLive::default());
    assert!(!has(cx, window, "chat-pending-1"), "the conversation's own number is the same message");
    assert!(has(cx, window, "chat-sent-picture-0-1"), "and its picture is still drawn");
    assert!(!has(cx, window, "chat-image-tile-0-1"));
}

/// D361: the tile's ✕ takes the picture and its token out; Backspace over
/// the token takes the tile. What is left goes as text alone.
#[gpui_kit::test]
fn a_picture_taken_out_is_not_sent(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    chat_update(cx, true, 0, Vec::new(), molf_proto::ChatLive::default());
    paste_picture(cx, window);
    press(cx, window, "chat-picture-remove-1");
    assert!(!has(cx, window, "chat-picture-1"));
    paste_picture(cx, window);
    assert!(has(cx, window, "chat-picture-1"), "numbered from one again in an empty draft");
    cx.simulate_keystrokes(window, "backspace backspace");
    cx.run_until_parked();
    assert!(!has(cx, window, "chat-pictures"), "the token deleted, its tile goes");
    cx.simulate_input(window, "only words");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted_with(&daemon), [("only words".to_string(), Vec::new())]);
}

/// D361: a picture that cannot reach the host keeps its message from going:
/// the message is refused with why, and nothing is typed.
#[gpui_kit::test]
fn a_message_whose_picture_failed_is_not_sent(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    chat_update(cx, true, 0, Vec::new(), molf_proto::ChatLive::default());
    daemon.0.refuse_upload.set(true);
    paste_picture(cx, window);
    cx.simulate_input(window, "see");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(submitted_with(&daemon).is_empty());
    assert!(has(cx, window, "chat-pending-1"), "the message stays, refused");
}
