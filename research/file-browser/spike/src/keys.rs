//! Key numbers from Ghostty 76e568b key/event.h. The engine encodes bytes.
pub fn physical(key: &str) -> u32 {
    match key {
        "enter" => 58,
        "backspace" => 53,
        "tab" => 64,
        "space" => 63,
        "escape" => 120,
        "up" => 78,
        "down" => 75,
        "left" => 76,
        "right" => 77,
        "home" => 71,
        "end" => 69,
        "pageup" => 74,
        "pagedown" => 73,
        "delete" => 68,
        "insert" => 72,
        key if key.len() == 1 => {
            let byte = key.as_bytes()[0].to_ascii_lowercase();
            match byte {
                b'a'..=b'z' => 20 + u32::from(byte - b'a'),
                b'0'..=b'9' => 6 + u32::from(byte - b'0'),
                _ => 0,
            }
        }
        _ => 0,
    }
}
