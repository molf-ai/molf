//! The settings window (C13).

use super::*;

/// `ctrl-,` opens it once: a second press brings the same window back, and
/// its own button closes it.
#[gpui_kit::test]
fn the_settings_window_is_one_window(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-,");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    cx.simulate_keystrokes(window, "ctrl-,");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2, "a second settings window");
    let settings = settings_window(cx);
    let mut vcx = VisualTestContext::from_window(settings, cx);
    let title = vcx.debug_bounds("settings-page-title");
    assert!(title.is_some());
    cx.update(|cx| {
        let _ = settings.update(cx, |_, window, cx| crate::gui::settings::close_for_tests(window, cx));
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings_window()).is_none());
}

/// The gear in the top bar is the way in for someone who knows no key.
#[gpui_kit::test]
fn the_gear_opens_the_settings_window(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    press(cx, window, "open-settings");
    assert_eq!(cx.windows().len(), 2);
    let settings = settings_window(cx);
    assert!(has(cx, settings, "settings-page-title"));
}

/// A switch of the window's own is a key of `settings.json`, written
/// through the file — and the terminal hears of it.
#[gpui_kit::test]
fn a_switch_writes_settings_json(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-terminal");
    press(cx, settings, "copy-on-select");
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(text.contains("\"copy_on_select\": true"), "{text}");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings().terminal.copy_on_select));
    // The segmented choice of the cursor, the same way.
    press(cx, settings, "cursor-shape-1");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"cursor\": \"bar\""), "{text}");
}

/// D301: the Notifications page turns asking for attention off in
/// `settings.json`.
#[gpui_kit::test]
fn the_attention_switch_writes_settings_json(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-notifications");
    press(cx, settings, "attention");
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(text.contains("\"attention\": false"), "{text}");
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).settings().agent.attention));
}

/// A setting of the daemon's is an edit sent to the daemon, which writes
/// the file; what the page shows is what the daemon says back.
#[gpui_kit::test]
fn a_daemon_setting_is_an_edit_for_the_daemon(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let settings = open_settings(cx, window, "nav-background");
    assert!(daemon.0.calls.borrow().iter().any(|c| matches!(c, Call::SubscribeDaemonSettings)));
    press(cx, settings, "tray");
    let edit = daemon.0.calls.borrow().iter().find_map(|c| match c {
        Call::EditDaemonSettings { edits } => Some(edits.clone()),
        _ => None,
    });
    let edit = edit.expect("no edit sent");
    assert_eq!(edit[0].path, ["tray"]);
    assert_eq!(edit[0].value, Some(serde_json::json!(false)));
    assert!(
        cx.update(|cx| !shell::shell(cx).read(cx).daemon_settings_of(crate::gui::table::LOCAL).unwrap().settings.tray)
    );
}

/// The pencil records the next keys; a key nobody has is saved at once,
/// the reset gives the shipped one back — both through `keymap.json`.
#[gpui_kit::test]
fn a_command_gets_new_keys_and_its_old_ones_back(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-keyboard");
    // The first row is "New terminal".
    press(cx, settings, "keys-change-0");
    cx.simulate_keystrokes(settings, "ctrl-alt-t");
    cx.run_until_parked();
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().keymap_file());
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(text.contains("\"ctrl-alt-t\": \"workspace::NewTerminal\""), "{text}");
    assert!(text.contains("\"ctrl-shift-t\": null"), "{text}");
    let keys = cx.update(|cx| {
        let loaded = shell::shell(cx).read(cx).keymap().loaded().clone();
        crate::gui::settings::keys_for_tests(&loaded, "workspace::NewTerminal")
    });
    assert_eq!(keys, ["ctrl-alt-t"]);

    press(cx, settings, "keys-reset-0");
    let keys = cx.update(|cx| {
        let loaded = shell::shell(cx).read(cx).keymap().loaded().clone();
        crate::gui::settings::keys_for_tests(&loaded, "workspace::NewTerminal")
    });
    assert_eq!(keys, ["ctrl-shift-t"]);
}

/// A key another command has is not taken without a question.
#[gpui_kit::test]
fn a_taken_key_asks_first(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-keyboard");
    press(cx, settings, "keys-change-0");
    cx.simulate_keystrokes(settings, "ctrl-shift-d");
    cx.run_until_parked();
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().keymap_file());
    assert!(!path.exists(), "saved without asking");
    assert!(has(cx, settings, "keys-recording"));
    press(cx, settings, "keys-save-anyway");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"ctrl-shift-d\": \"workspace::NewTerminal\""), "{text}");
}

/// D302, D336: Shut down daemon on the Sessions page is the one of the tray
/// and the palette — the daemon is asked once, and with only shells at
/// their prompts molf ends without a question.
#[gpui_kit::test]
fn the_settings_shut_down_is_the_one_shut_down(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 2, daemon.clone());
    let settings = open_settings(cx, window, "nav-sessions");
    press(cx, settings, "shut-down");
    assert!(!dialog_open(cx, settings));
    let calls = daemon.0.calls.borrow().clone();
    assert!(calls.iter().any(|call| matches!(call, Call::RunningPrograms)), "{calls:?}");
    assert_eq!(daemon.0.stops.get(), 1, "asked of the master");
    assert!(!calls.iter().any(|call| matches!(call, Call::Kill { .. })), "no stop of its own: {calls:?}");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).quitting()));
}

/// With a program running the question is asked where the button was.
#[gpui_kit::test]
fn the_settings_shut_down_asks_in_the_settings_window(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 2, daemon.clone());
    daemon.0.busy.borrow_mut().insert(1);
    let settings = open_settings(cx, window, "nav-sessions");
    press(cx, settings, "shut-down");
    assert!(dialog_open(cx, settings), "the question");
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).quitting()));
}
