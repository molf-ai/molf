//! Keystrokes as data: enough of GPUI's grammar to validate a keymap file and
//! to tell that `shift-ctrl-c` and `ctrl-shift-c` are one key, without GPUI.
//!
//! The grammar follows `gpui::Keystroke::parse` and is stricter in one place
//! on purpose: GPUI takes any word as a key name, so `ctrl-shfit-t` parses
//! there as a key called `shfit` and then never fires. Here a key is one
//! character or a name from the list below, and everything else is a problem
//! the person can see. `install` still runs GPUI's own parser and reports what
//! it refuses, so the two cannot disagree silently.

use std::fmt;

use molf_platform::Platform;
use molf_settings::problem::KeystrokeError;

/// Names GPUI's platform layers produce for keys that are not a character
/// (`gpui_linux/src/linux/platform.rs`, `gpui_macos/src/events.rs`).
const NAMED_KEYS: &[&str] = &[
    "enter",
    "tab",
    "space",
    "backspace",
    "delete",
    "escape",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
    "back",
    "forward",
    "cut",
    "copy",
    "paste",
    "new",
    "open",
    "save",
    "menu",
    // A modifier pressed alone, which GPUI spells like this.
    "shift",
    "control",
    "alt",
    "platform",
    "function",
];

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Keystroke {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// `cmd`, `super` or `win`.
    pub platform: bool,
    pub function: bool,
    pub key: String,
}

impl Keystroke {
    /// Parse one keystroke. `secondary` means `cmd` on macOS and `ctrl`
    /// elsewhere; which one is decided by the platform the keymap is loaded
    /// *for*, so the macOS defaults resolve correctly on a Linux test machine.
    pub fn parse(source: &str, platform: Platform) -> Result<Self, KeystrokeError> {
        let mut keystroke = Keystroke {
            ctrl: false,
            alt: false,
            shift: false,
            platform: false,
            function: false,
            key: String::new(),
        };

        // `ctrl--` is ctrl with the minus key: the last dash is the key.
        let (modifiers, key) = match source.strip_suffix('-') {
            Some(rest) if rest.is_empty() || rest.ends_with('-') => (rest, "-"),
            _ => match source.rsplit_once('-') {
                Some((modifiers, key)) => (modifiers, key),
                None => ("", source),
            },
        };

        for modifier in modifiers.split('-').filter(|part| !part.is_empty()) {
            match modifier.to_ascii_lowercase().as_str() {
                "ctrl" => keystroke.ctrl = true,
                "alt" => keystroke.alt = true,
                "shift" => keystroke.shift = true,
                "fn" => keystroke.function = true,
                "cmd" | "super" | "win" => keystroke.platform = true,
                "secondary" => match platform {
                    Platform::MacOs => keystroke.platform = true,
                    Platform::Linux => keystroke.ctrl = true,
                },
                other => {
                    return Err(KeystrokeError::NotAModifier {
                        modifier: other.to_string(),
                    });
                }
            }
        }

        let mut characters = key.chars();
        match (characters.next(), characters.next()) {
            (None, _) => return Err(KeystrokeError::NoKey),
            // GPUI reads a lone capital as shift plus the letter.
            (Some(only), None) if only.is_ascii_uppercase() => {
                keystroke.shift = true;
                keystroke.key = only.to_ascii_lowercase().to_string();
            }
            (Some(only), None) => keystroke.key = only.to_string(),
            _ => {
                let name = key.to_ascii_lowercase();
                let function_key = name
                    .strip_prefix('f')
                    .and_then(|number| number.parse::<u8>().ok())
                    .is_some_and(|number| (1..=35).contains(&number));
                if !function_key && !NAMED_KEYS.contains(&name.as_str()) {
                    return Err(KeystrokeError::NotAKey {
                        key: key.to_string(),
                    });
                }
                keystroke.key = name;
            }
        }
        Ok(keystroke)
    }
}

impl fmt::Display for Keystroke {
    /// The canonical spelling: modifiers in one fixed order. Two spellings of
    /// one key print the same, which is what the conflict detector compares.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [
            (self.ctrl, "ctrl-"),
            (self.alt, "alt-"),
            (self.shift, "shift-"),
            (self.platform, "cmd-"),
            (self.function, "fn-"),
        ] {
            if held {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)
    }
}

/// A binding's key: one keystroke, or several separated by spaces (a chord).
/// Returns the canonical spelling.
pub fn canonical(source: &str, platform: Platform) -> Result<String, KeystrokeError> {
    let keystrokes = source
        .split_whitespace()
        .map(|part| Keystroke::parse(part, platform).map(|keystroke| keystroke.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    if keystrokes.is_empty() {
        return Err(KeystrokeError::Empty);
    }
    Ok(keystrokes.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux(source: &str) -> Result<String, KeystrokeError> {
        canonical(source, Platform::Linux)
    }

    #[test]
    fn spellings_of_one_key_are_one_key() {
        assert_eq!(linux("shift-ctrl-c"), linux("ctrl-shift-c"));
        assert_eq!(linux("Ctrl-Shift-C").unwrap(), "ctrl-shift-c");
        assert_eq!(linux("ctrl-T").unwrap(), "ctrl-shift-t");
        assert_eq!(linux("super-a"), linux("cmd-a"));
        assert_eq!(linux("ctrl-k  ctrl-s").unwrap(), "ctrl-k ctrl-s");
    }

    #[test]
    fn secondary_depends_on_the_platform_asked_for() {
        assert_eq!(
            canonical("secondary-enter", Platform::Linux).unwrap(),
            "ctrl-enter"
        );
        assert_eq!(
            canonical("secondary-enter", Platform::MacOs).unwrap(),
            "cmd-enter"
        );
    }

    #[test]
    fn punctuation_and_named_keys() {
        assert_eq!(linux("ctrl-,").unwrap(), "ctrl-,");
        assert_eq!(linux("ctrl--").unwrap(), "ctrl--");
        assert_eq!(linux("-").unwrap(), "-");
        assert_eq!(linux("cmd-shift-[").unwrap(), "shift-cmd-[");
        assert_eq!(linux("shift-pageup").unwrap(), "shift-pageup");
        assert_eq!(linux("f12").unwrap(), "f12");
        assert_eq!(linux("alt-é").unwrap(), "alt-é");
    }

    #[test]
    fn what_is_not_a_key() {
        let not_a_modifier = |modifier: &str| KeystrokeError::NotAModifier {
            modifier: modifier.to_string(),
        };
        assert_eq!(linux("not-a-key"), Err(not_a_modifier("not")));
        assert_eq!(linux("ctrl-shfit-t"), Err(not_a_modifier("shfit")));
        assert_eq!(
            linux("ctrl-pgup"),
            Err(KeystrokeError::NotAKey {
                key: "pgup".to_string()
            })
        );
        assert!(linux("f99").is_err());
        assert_eq!(linux("ctrl-"), Err(KeystrokeError::NoKey));
        assert_eq!(linux(""), Err(KeystrokeError::Empty));
    }
}
