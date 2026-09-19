//! Chords are written the way the keymap writes them (`ctrl-shift-t`, K1), so a
//! scenario can be checked against `docs/spec/keymap.md` by eye. `xdotool`
//! wants X keysym names joined by `+`; this is the one place that knows both.

/// `ctrl-shift-pageup` → `ctrl+shift+Prior`.
pub fn to_xdotool(chord: &str) -> String {
    // A chord that ends in the minus key itself: `ctrl--`.
    let (modifiers, key) = match chord.strip_suffix("--") {
        Some(modifiers) => (modifiers, "-"),
        None if chord == "-" => ("", "-"),
        None => chord.rsplit_once('-').unwrap_or(("", chord)),
    };
    let mut parts: Vec<String> =
        modifiers.split('-').filter(|part| !part.is_empty()).map(|part| modifier(part).to_string()).collect();
    parts.push(keysym(key));
    parts.join("+")
}

fn modifier(name: &str) -> &str {
    match name {
        "cmd" | "super" | "win" => "super",
        // `secondary` is cmd on macOS and ctrl elsewhere; scenarios run on X11.
        "secondary" => "ctrl",
        other => other,
    }
}

fn keysym(key: &str) -> String {
    let named = match key {
        "enter" => "Return",
        "escape" => "Escape",
        "tab" => "Tab",
        "backspace" => "BackSpace",
        "delete" => "Delete",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Prior",
        "pagedown" => "Next",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "," => "comma",
        "." => "period",
        "-" => "minus",
        "[" => "bracketleft",
        "]" => "bracketright",
        "/" => "slash",
        // `f2` → `F2`; letters, digits and `space` are their own keysyms.
        other if other.len() > 1 && other.starts_with('f') && other[1..].bytes().all(|b| b.is_ascii_digit()) => {
            return other.to_uppercase();
        }
        other => other,
    };
    named.to_string()
}

#[cfg(test)]
mod tests {
    use super::to_xdotool;

    #[test]
    fn chords_of_the_default_keymap_translate() {
        assert_eq!(to_xdotool("ctrl-shift-t"), "ctrl+shift+t");
        assert_eq!(to_xdotool("ctrl-shift-pageup"), "ctrl+shift+Prior");
        assert_eq!(to_xdotool("ctrl-shift-alt-right"), "ctrl+shift+alt+Right");
        assert_eq!(to_xdotool("alt-3"), "alt+3");
        assert_eq!(to_xdotool("ctrl-,"), "ctrl+comma");
        assert_eq!(to_xdotool("ctrl--"), "ctrl+minus");
        assert_eq!(to_xdotool("enter"), "Return");
        assert_eq!(to_xdotool("f2"), "F2");
        assert_eq!(to_xdotool("-"), "minus");
    }
}
