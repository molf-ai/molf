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
