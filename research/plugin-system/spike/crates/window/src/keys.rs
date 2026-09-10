//! Keystrokes to bytes. Hand-rolled and minimal on purpose — libghostty-vt's
//! `key.h` is the real answer, and how far this table gets before a program
//! notices is part of what the assembly measures.

use gpui::Keystroke;

pub fn encode(keystroke: &Keystroke) -> Vec<u8> {
    let m = keystroke.modifiers;
    let key = keystroke.key.as_str();

    // xterm's modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
    let param = 1 + (m.shift as u8) + ((m.alt as u8) << 1) + ((m.control as u8) << 2);
    let csi = |code: &str, tilde: bool| -> Vec<u8> {
        if param == 1 {
            if tilde { format!("\x1b[{code}~") } else { format!("\x1b[{code}") }.into_bytes()
        } else if tilde {
            format!("\x1b[{code};{param}~").into_bytes()
        } else {
            format!("\x1b[1;{param}{code}").into_bytes()
        }
    };

    let bytes: Vec<u8> = match key {
        "enter" => vec![b'\r'],
        "backspace" => vec![0x7f],
        "tab" => {
            if m.shift { b"\x1b[Z".to_vec() } else { vec![b'\t'] }
        }
        "escape" => vec![0x1b],
        "space" => vec![b' '],
        "up" => csi("A", false),
        "down" => csi("B", false),
        "right" => csi("C", false),
        "left" => csi("D", false),
        "home" => csi("H", false),
        "end" => csi("F", false),
        "insert" => csi("2", true),
        "delete" => csi("3", true),
        "pageup" => csi("5", true),
        "pagedown" => csi("6", true),
        "f1" => b"\x1bOP".to_vec(),
        "f2" => b"\x1bOQ".to_vec(),
        "f3" => b"\x1bOR".to_vec(),
        "f4" => b"\x1bOS".to_vec(),
        "f5" => csi("15", true),
        "f6" => csi("17", true),
        "f7" => csi("18", true),
        "f8" => csi("19", true),
        "f9" => csi("20", true),
        "f10" => csi("21", true),
        "f11" => csi("23", true),
        "f12" => csi("24", true),
        _ => {
            if m.control && key.len() == 1 {
                let c = key.as_bytes()[0];
                match c.to_ascii_lowercase() {
                    l @ b'a'..=b'z' => vec![l - b'a' + 1],
                    b'[' => vec![0x1b],
                    b'\\' => vec![0x1c],
                    b']' => vec![0x1d],
                    b'^' | b'6' => vec![0x1e],
                    b'_' | b'-' => vec![0x1f],
                    b' ' | b'2' | b'@' => vec![0],
                    _ => Vec::new(),
                }
            } else {
                keystroke.key_char.as_ref().map(|text| text.as_bytes().to_vec()).unwrap_or_default()
            }
        }
    };

    // Alt sends ESC first, the way every xterm does.
    if m.alt && !bytes.is_empty() && !bytes.starts_with(b"\x1b") {
        let mut out = vec![0x1b];
        out.extend(bytes);
        return out;
    }
    bytes
}
