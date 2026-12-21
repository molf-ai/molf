//! A GPUI keystroke as the wire wants it.
//!
//! No encoding happens here. The window says which key, which modifiers and
//! what the key would type; the engine on the daemon turns that into bytes
//! with the modes of the program that will read them.

use gpui_kit::{Keystroke, Modifiers};
use molf_proto::{KeyAction, KeyInput, mods};

pub fn modifiers(modifiers: &Modifiers) -> u8 {
    let mut bits = 0;
    if modifiers.shift {
        bits |= mods::SHIFT;
    }
    if modifiers.control {
        bits |= mods::CTRL;
    }
    if modifiers.alt {
        bits |= mods::ALT;
    }
    if modifiers.platform {
        bits |= mods::PLATFORM;
    }
    bits
}

pub fn key_input(keystroke: &Keystroke, action: KeyAction) -> KeyInput {
    KeyInput {
        key: keystroke.key.clone(),
        mods: modifiers(&keystroke.modifiers),
        text: keystroke.key_char.clone(),
        action,
    }
}

/// `terminal::SendKeystroke` carries a keystroke as text (`ctrl-shift-c`), the
/// way a keymap file spells it.
pub fn parse(source: &str, os: gpui_kit::OperatingSystem) -> Option<KeyInput> {
    let keystroke = Keystroke::parse_with_os(source, os).ok()?;
    Some(key_input(&keystroke, KeyAction::Press))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keystroke_from_a_keymap_file_becomes_a_key_event() {
        let key = parse("ctrl-shift-t", gpui_kit::OperatingSystem::Linux).unwrap();
        assert_eq!(key.key, "t");
        assert_eq!(key.mods, mods::CTRL | mods::SHIFT);
        assert!(parse("not-a-key-at-all-", gpui_kit::OperatingSystem::Linux).is_none());
    }
}
