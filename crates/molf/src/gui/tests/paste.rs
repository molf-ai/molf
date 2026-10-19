//! A paste of several lines and the question before it (T5): Enter is
//! Paste, Cancel pastes nothing, and "Don't ask again" with Paste turns the
//! question off until the settings' Terminal page turns it on (D450). A
//! program with bracketed paste on is not asked about (D450).

use gpui_kit::ClipboardItem;

use super::*;

/// What went to session 1's program as pastes, in order.
fn pastes(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).expect("its terminal").clone();
        view.read(cx).pastes()
    })
}

/// `terminal.confirm_multiline_paste` as the window holds it.
fn asks(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| shell::shell(cx).read(cx).settings().terminal.confirm_multiline_paste)
}

/// Session 1's program with bracketed paste on or off, as its daemon says
/// it: a whole screen carrying the mode.
fn bracketed(cx: &mut TestAppContext, on: bool) {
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
        mouse: None,
        bracketed_paste: Some(on),
    };
    let update = Update::Screen { delta };
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, update, cx)));
    cx.run_until_parked();
}

/// `text` on the clipboard and the paste key pressed in the terminal.
fn paste(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
    cx.simulate_keystrokes(window, "ctrl-shift-v");
    cx.run_until_parked();
}

/// D450: the box ticked and Paste pressed pastes and writes
/// `terminal.confirm_multiline_paste: false`; the next paste of several
/// lines goes in without a question; the Terminal page's switch brings the
/// question back.
#[gpui_kit::test]
fn dont_ask_again_turns_the_paste_question_off(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    paste(cx, window, "echo one\necho two\n");
    assert!(dialog_open(cx, window), "two lines: asked");
    assert!(pastes(cx).is_empty(), "nothing goes in before the answer");
    press(cx, window, "paste-dont-ask");
    press(cx, window, "paste-ok");
    assert!(!dialog_open(cx, window));
    assert_eq!(pastes(cx), ["echo one\necho two\n"]);
    assert!(settings_text(cx).contains("\"confirm_multiline_paste\": false"), "{}", settings_text(cx));
    assert!(!asks(cx));

    paste(cx, window, "ls\npwd");
    assert!(!dialog_open(cx, window), "not asked again");
    assert_eq!(pastes(cx), ["echo one\necho two\n", "ls\npwd"], "it went in at once");

    let settings = open_settings(cx, window, "nav-terminal");
    // Tall enough that the row is on view, not scrolled below.
    cx.simulate_window_resize(settings, gpui_kit::size(px(1000.), px(2400.)));
    press(cx, settings, "confirm-paste");
    assert!(settings_text(cx).contains("\"confirm_multiline_paste\": true"), "{}", settings_text(cx));
    assert!(asks(cx));
    paste(cx, window, "make\nmake test");
    assert!(dialog_open(cx, window), "asked again");
    assert_eq!(pastes(cx).len(), 2, "and nothing went in before the answer");
}

/// D450: Enter is Paste, the default button, and takes the box with it, as
/// in the stop questions (D444); Cancel pastes nothing and turns nothing
/// off, ticked or not; a single line never asks.
#[gpui_kit::test]
fn enter_pastes_and_cancel_keeps_the_question(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    paste(cx, window, "one line\n");
    assert!(!dialog_open(cx, window), "one line, its line break aside: no question");
    assert_eq!(pastes(cx), ["one line\n"]);

    paste(cx, window, "a\nb");
    assert!(dialog_open(cx, window));
    press(cx, window, "paste-dont-ask");
    press(cx, window, "paste-cancel");
    assert!(!dialog_open(cx, window));
    assert_eq!(pastes(cx).len(), 1, "Cancel pastes nothing");
    assert!(asks(cx), "and turns nothing off");

    paste(cx, window, "a\nb");
    assert!(dialog_open(cx, window), "a fresh question, its box clear");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
    assert_eq!(pastes(cx), ["one line\n", "a\nb"], "Enter pasted");
    assert!(asks(cx), "the box was not ticked");

    paste(cx, window, "c\nd");
    press(cx, window, "paste-dont-ask");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
    assert_eq!(pastes(cx), ["one line\n", "a\nb", "c\nd"]);
    assert!(!asks(cx), "Enter took the box with it");
    paste(cx, window, "e\nf");
    assert!(!dialog_open(cx, window), "not asked again");
    assert_eq!(pastes(cx).len(), 4);
}

/// D450: a program with bracketed paste on — zsh, bash and fish at their
/// prompt, Claude Code — takes several lines framed and runs none of them,
/// so they go in at once; with the mode off the question is back, and the
/// end of the frame inside the text is asked about even with it on. The
/// key is never touched.
#[gpui_kit::test]
fn a_program_with_bracketed_paste_is_not_asked_about(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    bracketed(cx, true);
    paste(cx, window, "echo one\necho two\n");
    assert!(!dialog_open(cx, window), "bracketed: no question");
    assert_eq!(pastes(cx), ["echo one\necho two\n"], "it went in at once");

    paste(cx, window, "a\n\x1b[201~echo escaped\n");
    assert!(dialog_open(cx, window), "the end of the frame in the text: asked");
    press(cx, window, "paste-cancel");
    assert!(!dialog_open(cx, window));
    assert_eq!(pastes(cx).len(), 1);

    bracketed(cx, false);
    paste(cx, window, "make\nmake test");
    assert!(dialog_open(cx, window), "the mode off: asked");
    press(cx, window, "paste-ok");
    assert_eq!(pastes(cx), ["echo one\necho two\n", "make\nmake test"]);
    assert!(asks(cx), "nothing was turned off");
}
