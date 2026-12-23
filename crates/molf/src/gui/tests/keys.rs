//! Whose a held key is.

use gpui_kit::{KeyDownEvent, Keystroke, PlatformInput};
use molf_proto::KeyAction::{self, Press, Repeat};

use super::*;

fn key_down(cx: &mut TestAppContext, window: AnyWindowHandle, key: &'static str, is_held: bool) {
    let keystroke = Keystroke::parse(key).expect("a keystroke");
    let event = KeyDownEvent { keystroke, is_held, prefer_character_input: false };
    act(cx, window, |window, cx| window.dispatch_event(PlatformInput::KeyDown(event), cx));
}

/// What the session's program was sent since the last look.
fn heard(cx: &mut TestAppContext, session: u64) -> Vec<KeyAction> {
    cx.update(|cx| shell::shell(cx).read(cx).view(SessionId::new(0, session)).expect("a view").read(cx).keys.take())
}

/// The ctrl-d that ended a shell, still held, does not end the next one: the
/// tab that came forward hears nothing until a key goes down there.
#[gpui_kit::test]
fn a_held_key_does_not_follow_into_the_next_tab(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    // Pressed in the first once: that was long ago when it comes back.
    cx.simulate_keystrokes(window, "ctrl-1");
    key_down(cx, window, "ctrl-d", false);
    cx.simulate_keystrokes(window, "ctrl-2");
    assert!(terminal_focused(window, 2, cx));
    heard(cx, 1);

    key_down(cx, window, "ctrl-d", false);
    key_down(cx, window, "ctrl-d", true);
    assert_eq!(heard(cx, 2), [Press, Repeat]);

    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(crate::gui::table::LOCAL, Update::SessionRemoved { session: molf_proto::SessionId(2) }, cx)
        })
    });
    cx.run_until_parked();
    assert!(terminal_focused(window, 1, cx));
    key_down(cx, window, "ctrl-d", true);
    assert_eq!(heard(cx, 1), []);

    key_down(cx, window, "ctrl-d", false);
    key_down(cx, window, "ctrl-d", true);
    assert_eq!(heard(cx, 1), [Press, Repeat]);
}

/// Nor the shell that took the ended one's place in the same tab.
#[gpui_kit::test]
fn a_held_key_does_not_follow_into_a_new_process(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    key_down(cx, window, "ctrl-d", false);
    change(cx, 1, |info| info.incarnation += 1);
    heard(cx, 1);
    key_down(cx, window, "ctrl-d", true);
    assert_eq!(heard(cx, 1), []);
}
