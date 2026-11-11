//! The two keys a pseudoconsole cannot be told in plain VT.
//!
//! ConPTY turns the bytes it reads back into console key records, and what
//! the engine sends for these two keys does not survive that: Shift+Enter
//! is `CSI 27;2;13~` (the engine's own form when no program asked for a
//! protocol), which ConPTY's parser drops without a key — measured on the
//! stand — or `\r`, the same as Enter, so an agent cannot start a new line
//! in its prompt; a lone `ESC` starts a sequence for ConPTY's parser, which
//! waits for the rest and hands the key on late or glued to the next one.
//! ConPTY asks its terminal for the record form when it starts
//! (`CSI ?9001h`, win32-input-mode); the engine does not speak it, so the
//! two keys that need it are written here as records:
//! `CSI Vk;Sc;Uc;Kd;Cs;Rc _` — virtual key, scan code, the character, down,
//! the modifier state, the repeat.
//!
//! Only those forms are replaced: a program that asked for the kitty
//! keyboard gets the engine's `CSI 13;2u`, which ConPTY passes through. One
//! that asked for modifyOtherKeys gets the record too — the same bytes as
//! the engine's default, and ConPTY would drop them either way. herdr does
//! the same (`encode_windows_conpty_fallback`), and the bytes are theirs; that ConPTY
//! reads them as these keys is the stand's to show (spec/windows.md, slice
//! 4).

use crate::{KeyAction, mods};

/// Shift+Enter: down only, as a key typed on a console. 16 is
/// `SHIFT_PRESSED`.
const SHIFT_ENTER: &[u8] = b"\x1b[13;28;13;1;16;1_";
/// Esc: down and up, so nothing is left waiting for the release.
const ESCAPE: &[u8] = b"\x1b[27;1;27;1;0;1_\x1b[27;1;27;0;0;1_";

/// `encoded` as a pseudoconsole needs it: the engine's bytes, except for the
/// two keys above in the forms ConPTY cannot read as them.
pub(crate) fn for_conpty(key: &str, held: u8, action: KeyAction, encoded: Vec<u8>) -> Vec<u8> {
    if action != KeyAction::Press {
        return encoded;
    }
    match (key, held & 0x0f, encoded.as_slice()) {
        ("enter", mods::SHIFT, b"\r" | b"\x1b[27;2;13~") => SHIFT_ENTER.to_vec(),
        ("escape", 0, b"\x1b") => ESCAPE.to_vec(),
        _ => encoded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_enter_and_a_lone_esc_become_console_records() {
        assert_eq!(for_conpty("enter", mods::SHIFT, KeyAction::Press, b"\r".to_vec()), SHIFT_ENTER);
        assert_eq!(for_conpty("enter", mods::SHIFT, KeyAction::Press, b"\x1b[27;2;13~".to_vec()), SHIFT_ENTER);
        assert_eq!(for_conpty("escape", 0, KeyAction::Press, b"\x1b".to_vec()), ESCAPE);
    }

    #[test]
    fn everything_else_is_the_engines() {
        let same = |key: &str, held: u8, action: KeyAction, bytes: &[u8]| {
            assert_eq!(for_conpty(key, held, action, bytes.to_vec()), bytes, "{key} {held} {action:?}");
        };
        same("enter", 0, KeyAction::Press, b"\r");
        same("enter", mods::SHIFT | mods::CTRL, KeyAction::Press, b"\r");
        // What the engine says when the program asked for kitty keys.
        same("enter", mods::SHIFT, KeyAction::Press, b"\x1b[13;2u");
        same("escape", 0, KeyAction::Press, b"\x1b[27u");
        same("escape", mods::ALT, KeyAction::Press, b"\x1b\x1b");
        same("escape", 0, KeyAction::Release, b"");
        same("escape", 0, KeyAction::Repeat, b"\x1b");
        same("a", 0, KeyAction::Press, b"a");
    }
}
