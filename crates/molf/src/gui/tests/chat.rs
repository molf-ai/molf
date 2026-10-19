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

/// D440: a choice held through a turn waits, too, for the daemon's queued
/// message that goes in as the turn ends — typed in the same instant, the
/// command could join it. A message whose delivery failed goes nowhere by
/// itself and holds nothing.
#[gpui_kit::test]
fn a_held_model_waits_for_the_queued_message(cx: &mut TestAppContext) {
    use molf_proto::{AgentState, QueuedMessage};
    let (daemon, window) = chat_shown(cx, AgentState::Working);
    chat_update(cx, true, 0, Vec::new(), molf_proto::ChatLive::default());
    let queue = |cx: &mut TestAppContext, failed: Option<bool>| {
        change(cx, 1, |info| {
            info.queued = failed
                .map(|delivery_failed| QueuedMessage { id: 1, preview: "hello".into(), delivery_failed })
                .into_iter()
                .collect();
        })
    };
    press(cx, window, "chat-model-pill");
    press(cx, window, "chat-model-haiku");
    queue(cx, Some(false));
    claude(cx, AgentState::Done);
    assert!(submitted_commands(&daemon).is_empty(), "the queued message goes first");
    queue(cx, None);
    assert_eq!(submitted_commands(&daemon), ["/model haiku"], "and the choice once it went");

    queue(cx, Some(false));
    press(cx, window, "chat-model-pill");
    press(cx, window, "chat-model-sonnet");
    assert_eq!(submitted_commands(&daemon).len(), 1, "picked at the prompt, with a message about to go: held");
    queue(cx, Some(true));
    assert_eq!(submitted_commands(&daemon), ["/model haiku", "/model sonnet"], "a failed one holds nothing");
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

fn microphone(cx: &mut TestAppContext) {
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, _| {
            shell.voice.open_with(|_, ended| {
                let (recorder, feed) = molf_voice::Recorder::fed(molf_voice::SAMPLE_RATE, ended);
                feed.push(&vec![1200; molf_voice::SAMPLE_RATE as usize]);
                Ok(recorder)
            });
        })
    });
}

#[gpui_kit::test]
fn chat_dictation_warms_on_focus_and_inserts_at_the_cursor_without_sending(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    microphone(cx);
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::PrepareTranscribe)), 1);
    chat_update(cx, true, 0, Vec::new(), molf_proto::ChatLive::default());
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::PrepareTranscribe)), 1, "redraws do not warm again");
    press(cx, window, "mode-terminal");
    assert!(!has(cx, window, "chat"));
    assert!(terminal_focused(window, 1, cx));
    press(cx, window, "mode-chat");
    assert!(has(cx, window, "chat"));
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::PrepareTranscribe)), 2, "refocusing warms again");
    *daemon.0.transcription.borrow_mut() = Some(CallResult::Text { text: "dictated ".into() });
    cx.simulate_input(window, "before after");
    cx.simulate_keystrokes(window, "left left left left left");
    let bounds = VisualTestContext::from_window(window, cx).debug_bounds("chat-mic").unwrap();
    press(cx, window, "chat-mic");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).dictation().unwrap().is_recording()));
    assert_eq!(VisualTestContext::from_window(window, cx).debug_bounds("chat-mic"), Some(bounds));
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(submitted(&daemon).is_empty(), "Enter stops, it never sends the draft");
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::Transcribe { audio } if audio.starts_with(b"RIFF"))), 1);
    assert!(cx.update(|cx| shell::shell(cx).read(cx).dictation().is_none()));
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["before dictated after"]);

    press(cx, window, "chat-mic");
    press(cx, window, "chat-mic");
    assert_eq!(submitted(&daemon).len(), 1, "the second click only inserts");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["before dictated after", "dictated"]);
}

#[gpui_kit::test]
fn chat_escape_cancels_recording_and_late_recognition_without_losing_the_draft(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    microphone(cx);
    cx.simulate_input(window, "keep this");
    press(cx, window, "chat-mic");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert!(cx.update(|cx| shell::shell(cx).read(cx).dictation().is_none()));
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::Transcribe { .. })), 0);
    daemon.0.hold_transcription.set(true);
    press(cx, window, "chat-mic");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(daemon.0.transcription_replies.borrow().len(), 1);
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    press(cx, window, "chat-mic");
    daemon.0.transcription_replies.borrow_mut().pop().unwrap()();
    cx.run_until_parked();
    assert!(
        cx.update(|cx| shell::shell(cx).read(cx).dictation().unwrap().is_recording()),
        "the old reply cannot finish the new recording"
    );
    cx.simulate_keystrokes(window, "escape enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["keep this"]);
}

#[gpui_kit::test]
fn chat_dictation_failures_use_notices_and_leave_the_draft(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    microphone(cx);
    *daemon.0.transcription.borrow_mut() =
        Some(CallResult::Error(molf_proto::CallError::voice(molf_proto::VoiceFailure::Recogniser {
            message: "test recogniser failure".into(),
        })));
    cx.simulate_input(window, "draft");
    press(cx, window, "chat-mic");
    press(cx, window, "chat-mic");
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert!(said.iter().any(|text| text.contains("test recogniser failure")), "{said:?}");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["draft"]);
}

#[gpui_kit::test]
fn chat_dictation_uses_its_session_host_even_with_a_voice_override(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    launch_with_settings(cx, daemon.clone(), Some(r#"{"hosts":["devbox"],"voice":{"host":"devbox"}}"#));
    let window = cx.windows()[0];
    claude(cx, molf_proto::AgentState::Present);
    press(cx, window, "mode-chat");
    microphone(cx);
    press(cx, window, "chat-mic");
    press(cx, window, "chat-mic");
    assert!(calls_of(&daemon, |call| matches!(call, Call::PrepareTranscribe)) > 0);
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::Transcribe { .. })), 1);
    let other = Others::get(cx, "devbox");
    assert_eq!(calls_of(&other, |call| matches!(call, Call::Transcribe { .. } | Call::PrepareTranscribe)), 0);
}

fn sync_session(cx: &mut TestAppContext, daemon: &Daemon) {
    let info = cx.update(|cx| shell::shell(cx).read(cx).session(SessionId::new(0, 1)).unwrap().clone());
    daemon.0.sessions.borrow_mut()[0] = info;
}

#[gpui_kit::test]
fn working_chat_queues_messages_and_cancels_the_selected_pill(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Working);
    sync_session(cx, &daemon);
    cx.simulate_input(window, "next turn");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(
        calls_of(
            &daemon,
            |call| matches!(call, Call::Enqueue { text, session, incarnation: 1, .. } if text == "next turn" && session.0 == 1)
        ),
        1
    );
    assert!(submitted(&daemon).is_empty());
    assert!(has(cx, window, "chat-queued-1"));
    assert!(!has(cx, window, "chat-pending-1"), "the daemon's pill replaces the local send");
    cx.simulate_input(window, "one more");
    press(cx, window, "chat-send");
    assert!(has(cx, window, "chat-queued-2"));
    press(cx, window, "chat-dequeue-1");
    assert!(!has(cx, window, "chat-queued-1") && has(cx, window, "chat-queued-2"));
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::Dequeue { session, id: 1 } if session.0 == 1)), 1);
    change(cx, 1, |info| info.queued.clear());
    assert!(!has(cx, window, "chat-queue"), "delivery news removes the pills");
}

#[gpui_kit::test]
fn chat_queue_shows_other_clients_messages_and_keeps_refusals_retryable(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Waiting);
    change(cx, 1, |info| {
        info.queued.push(molf_proto::QueuedMessage { id: 42, preview: "from the phone".into(), delivery_failed: true })
    });
    assert!(has(cx, window, "chat-queued-42"));
    sync_session(cx, &daemon);
    daemon.0.refuse_queue.set(true);
    cx.simulate_input(window, "keep for retry");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(submitted(&daemon).is_empty(), "permission waits are not free prompts");
    assert!(has(cx, window, "chat-pending-1"), "a refusal keeps the text");
    assert!(has(cx, window, "chat-queued-42"), "the existing queue stays");
}

#[gpui_kit::test]
fn a_queued_picture_uses_the_same_attachment_offsets_as_submit(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Working);
    sync_session(cx, &daemon);
    cx.simulate_input(window, "look at ");
    paste_picture(cx, window);
    cx.simulate_input(window, "please");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    let calls = daemon.0.calls.borrow();
    let queued = calls
        .iter()
        .find_map(|call| match call {
            Call::Enqueue { text, attachments, .. } => Some((text, attachments)),
            _ => None,
        })
        .unwrap();
    assert_eq!(queued.0, "look at  please");
    assert_eq!(queued.1.len(), 1);
    assert_eq!(queued.1[0].at, 8);
    assert!(queued.1[0].path.display().starts_with("/r/uploads/1/"));
    assert!(has(cx, window, "chat-queued-1"));
    assert!(submitted(&daemon).is_empty());
}

#[gpui_kit::test]
fn chat_dictation_stays_with_its_composer_after_changing_tabs(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    microphone(cx);
    cx.simulate_input(window, "original ");
    press(cx, window, "chat-mic");
    cx.simulate_keystrokes(window, "ctrl-shift-t");
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).dictation().unwrap().target.session), SessionId::new(0, 1));
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "alt-1");
    cx.run_until_parked();
    assert!(submitted(&daemon).is_empty());
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["original dictated words"]);
}

#[gpui_kit::test]
fn chat_does_not_prepare_or_record_when_its_host_has_voice_off(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.voice_off.set(true);
    let window = start_with(cx, 1, daemon.clone());
    claude(cx, molf_proto::AgentState::Present);
    press(cx, window, "mode-chat");
    microphone(cx);
    press(cx, window, "chat-mic");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).dictation().is_none()));
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::PrepareTranscribe | Call::Transcribe { .. })), 0);
}

#[gpui_kit::test]
fn chat_dictation_for_a_replaced_session_is_kept_in_the_clipboard(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    microphone(cx);
    daemon.0.hold_transcription.set(true);
    press(cx, window, "chat-mic");
    press(cx, window, "chat-mic");
    change(cx, 1, |info| info.incarnation += 1);
    daemon.0.transcription_replies.borrow_mut().pop().unwrap()();
    cx.run_until_parked();
    let text = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(text.as_deref(), Some("dictated words"));
    assert!(cx.update(|cx| shell::shell(cx).read(cx).said.iter().any(|text| text.contains("clipboard"))));
    assert!(submitted(&daemon).is_empty());
}

/// D429, V5: a dictation for another editor is not this composer's. Enter
/// sends its draft whatever that one is doing; Esc throws that one away
/// only while the microphone is open, as from every terminal, and while its
/// text is on the way Esc is the agent's interrupt, not the end of the text.
#[gpui_kit::test]
fn chat_keys_leave_a_terminals_dictation_alone(cx: &mut TestAppContext) {
    use crate::gui::voice::Phase;
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    microphone(cx);
    let dictation = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).dictation().map(|d| (d.phase, d.target.session)))
    };
    let terminal = SessionId::new(0, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-t");
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    assert_eq!(dictation(cx), Some((Phase::Recording, terminal)));

    cx.simulate_keystrokes(window, "alt-1");
    cx.run_until_parked();
    assert!(has(cx, window, "chat"));
    cx.simulate_input(window, "while it records");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["while it records"], "Enter sends this draft");
    assert_eq!(dictation(cx), Some((Phase::Recording, terminal)), "and the terminal's recording goes on");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert_eq!(dictation(cx), None, "Esc discards an open microphone from anywhere");

    daemon.0.hold_transcription.set(true);
    cx.simulate_keystrokes(window, "alt-2");
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    assert_eq!(dictation(cx), Some((Phase::Transcribing, terminal)));
    cx.simulate_keystrokes(window, "alt-1");
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert_eq!(dictation(cx), Some((Phase::Transcribing, terminal)), "the terminal's text is still coming");
    cx.simulate_input(window, "while it transcribes");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["while it records", "while it transcribes"]);
    let reply = daemon.0.transcription_replies.borrow_mut().pop().unwrap();
    reply();
    cx.run_until_parked();
    assert_eq!(dictation(cx), None);
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert!(!said.iter().any(|text| text.contains("clipboard")), "the text reached its terminal: {said:?}");
}

/// D429: the queue is first in, first out from the composer on. A message
/// written after one whose picture is still on its way to the host waits
/// for it, rather than reaching the agent first.
#[gpui_kit::test]
fn a_message_waits_for_the_picture_of_the_one_before_it(cx: &mut TestAppContext) {
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Working);
    sync_session(cx, &daemon);
    daemon.0.hold_uploads.set(true);
    let enqueued = |daemon: &Daemon| -> Vec<String> {
        daemon
            .0
            .calls
            .borrow()
            .iter()
            .filter_map(|call| match call {
                Call::Enqueue { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    cx.simulate_input(window, "look at ");
    paste_picture(cx, window);
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    cx.simulate_input(window, "and fix the header");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(uploads(&daemon), 1);
    assert!(enqueued(&daemon).is_empty(), "the second waits for the first: {:?}", enqueued(&daemon));
    assert!(has(cx, window, "chat-pending-1") && has(cx, window, "chat-pending-2"), "both shown meanwhile");

    let reply = daemon.0.upload_replies.borrow_mut().pop().unwrap();
    reply();
    cx.run_until_parked();
    let texts = enqueued(&daemon);
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert_eq!(texts[0].trim_end(), "look at", "the first first");
    assert_eq!(texts[1], "and fix the header");
}

/// The working line stands in the reading column over the composer, its
/// Stop at the composer's right edge, not the window's, however wide the
/// window is (owner's screenshot: "Claude is working…" at the window's left
/// edge, Stop at its right).
#[gpui_kit::test]
fn the_working_line_keeps_to_the_composer_s_column(cx: &mut TestAppContext) {
    let (_daemon, window) = chat_shown(cx, molf_proto::AgentState::Working);
    cx.simulate_window_resize(window, gpui_kit::size(px(2000.), px(900.)));
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window, cx);
    let line = vcx.debug_bounds("chat-status").expect("the working line");
    let column = vcx.debug_bounds("chat-composer-column").expect("the composer's column");
    let stop = vcx.debug_bounds("chat-stop").expect("Stop");
    assert!(
        line.left() >= column.left() && line.right() <= column.right(),
        "the line {line:?} inside the column {column:?}"
    );
    assert!(stop.right() <= column.right(), "Stop {stop:?} within the column {column:?}");
}

/// What the clipboard holds as text; empty when nothing.
fn clipboard(cx: &mut TestAppContext) -> String {
    cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text())).unwrap_or_default()
}

fn set_clipboard(cx: &mut TestAppContext, text: &str) {
    cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text.to_string())));
}

/// A drag along the first line of `selector`, from just inside its left
/// edge (plus `inset`, its padding) to just inside its right one.
fn drag_along(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str, inset: f32) {
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let bounds = vcx.debug_bounds(selector).unwrap_or_else(|| panic!("no element {selector}"));
    let line = bounds.top() + px(inset) + px(8.);
    drag(&mut vcx, point(bounds.left() + px(inset) + px(1.), line), point(bounds.right() - px(1.), line));
}

/// The chat's field takes the keyboard back, as a change of the layout
/// gives it back.
fn focus_field(cx: &mut TestAppContext, window: AnyWindowHandle) {
    VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).unwrap().clone();
        let field = gpui_kit::Focusable::focus_handle(view.read(cx), cx);
        window.focus(&field, cx);
    });
    cx.run_until_parked();
}

/// D443: text in the chat is selected with the mouse and ⌘C (ctrl-c here)
/// copies it — an answer, a bubble, a tool's output — whether the keyboard
/// stayed where the press put it or went back to the field. A drag that
/// leaves its message stays inside it.
#[gpui_kit::test]
fn text_in_the_chat_is_selected_and_copied(cx: &mut TestAppContext) {
    use molf_proto::{ChatItem, ChatLive};
    let (_, window) = chat_shown(cx, molf_proto::AgentState::Present);
    chat_update(
        cx,
        true,
        0,
        vec![
            ChatItem::User { text: "make the build green".into(), images: 0 },
            ChatItem::Assistant { text: "The build is green again".into() },
            ChatItem::Tool { id: "t1".into(), name: "Bash".into(), summary: "cargo test".into(), detail: Vec::new() },
            ChatItem::Result { id: "t1".into(), text: "test result: ok".into(), error: false },
        ],
        ChatLive::default(),
    );
    set_clipboard(cx, "before");

    drag_along(cx, window, "chat-assistant-1", 0.);
    assert_eq!(clipboard(cx), "before", "a selection alone copies nothing");
    cx.simulate_keystrokes(window, "secondary-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx), "The build is green again");

    // The field has the keyboard again and nothing of its own selected:
    // the key still copies what is selected in the conversation.
    set_clipboard(cx, "before");
    focus_field(cx, window);
    cx.simulate_keystrokes(window, "secondary-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx), "The build is green again", "copied from the field too");

    // The person's own bubble, inside its padding.
    drag_along(cx, window, "chat-user-0", 14.);
    cx.simulate_keystrokes(window, "secondary-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx), "make the build green");

    // A drag from the bubble down into the answer stays in the bubble.
    let mut vcx = VisualTestContext::from_window(window, cx);
    let bubble = vcx.debug_bounds("chat-user-0").unwrap();
    let answer = vcx.debug_bounds("chat-assistant-1").unwrap();
    let from = point(bubble.left() + px(15.), bubble.top() + px(16.));
    drag(&mut vcx, from, point(answer.center().x, answer.top() + px(8.)));
    set_clipboard(cx, "before");
    cx.simulate_keystrokes(window, "secondary-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx), "make the build green", "nothing of the answer");

    // A tool's output, opened.
    press(cx, window, "chat-tool-2");
    drag_along(cx, window, "chat-tool-output-2", 10.);
    cx.simulate_keystrokes(window, "secondary-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx), "test result: ok");
}

/// D443: a click in an answer gives it the keyboard; ⌘A (ctrl-a here) then
/// selects the whole of it, and ⌘C copies it as it reads.
#[gpui_kit::test]
fn select_all_in_an_answer_takes_all_of_it(cx: &mut TestAppContext) {
    use molf_proto::{ChatItem, ChatLive};
    let (_, window) = chat_shown(cx, molf_proto::AgentState::Present);
    chat_update(
        cx,
        true,
        0,
        vec![
            ChatItem::User { text: "and the docs".into(), images: 0 },
            ChatItem::Assistant { text: "**Done.** The docs say it now.".into() },
        ],
        ChatLive::default(),
    );
    press(cx, window, "chat-assistant-1");
    cx.simulate_keystrokes(window, "secondary-a");
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "secondary-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx), "Done. The docs say it now.");
}

/// D443: a right click on a message offers Copy, which takes the whole
/// message — an answer as the Markdown it is; a code block's own button
/// copies its code alone.
#[gpui_kit::test]
fn copy_in_a_message_s_menu_takes_all_of_it(cx: &mut TestAppContext) {
    use molf_proto::{ChatItem, ChatLive};
    let (_, window) = chat_shown(cx, molf_proto::AgentState::Present);
    let question = "where does it start?";
    let answer = "In `main.rs`:\n\n```rust\nfn main() {}\n```";
    chat_update(
        cx,
        true,
        0,
        vec![ChatItem::User { text: question.into(), images: 0 }, ChatItem::Assistant { text: answer.into() }],
        ChatLive::default(),
    );
    for (message, text) in [("chat-assistant-1", answer), ("chat-user-0", question)] {
        set_clipboard(cx, "before");
        let mut vcx = VisualTestContext::from_window(window, cx);
        let at = center(&mut vcx, message);
        vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_keystrokes(window, "down enter");
        cx.run_until_parked();
        assert_eq!(clipboard(cx), text, "{message}");
    }

    set_clipboard(cx, "before");
    press(cx, window, "chat-code-copy-1");
    assert_eq!(clipboard(cx).trim_end(), "fn main() {}");
}

/// D443: with nothing selected the key keeps its meaning — nothing is
/// copied, nothing is sent, the draft stays — and a selection in the field
/// itself is still the field's to copy.
#[gpui_kit::test]
fn the_copy_key_without_a_selection_keeps_its_meaning(cx: &mut TestAppContext) {
    use molf_proto::{ChatItem, ChatLive};
    let (daemon, window) = chat_shown(cx, molf_proto::AgentState::Present);
    chat_update(
        cx,
        true,
        0,
        vec![ChatItem::User { text: "hello".into(), images: 0 }, ChatItem::Assistant { text: "Hi there".into() }],
        ChatLive::default(),
    );
    set_clipboard(cx, "before");
    cx.simulate_input(window, "half a thought");
    cx.simulate_keystrokes(window, "secondary-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx), "before", "nothing selected: nothing copied");
    assert!(submitted(&daemon).is_empty(), "and nothing sent");
    assert_eq!(calls_of(&daemon, |call| matches!(call, Call::Enqueue { .. })), 0);

    // A selection in the conversation, then a click into the field: the
    // click lets it go, and the key is the field's again.
    drag_along(cx, window, "chat-assistant-1", 0.);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let field = center(&mut vcx, "chat-composer");
    vcx.simulate_click(field, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "secondary-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx), "before", "the click let the selection go");

    cx.simulate_keystrokes(window, "secondary-a secondary-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx), "half a thought", "the field's own selection");
    cx.simulate_keystrokes(window, "end enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), ["half a thought"], "the draft was there all along");
}
