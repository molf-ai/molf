//! Bytes to text, or an honest refusal (V3, V13).
//!
//! An extension proves nothing about an encoding, so the bytes decide. There
//! is no lossy path: a replacement character shown in a diff is a character
//! the person might stage without ever having seen the real one.

/// Why bytes are not shown as text. Stable words: they travel in the
/// diagnostic `message` of an `unsupported` error.
pub(crate) const REASON_BINARY: &str = "binary";
pub(crate) const REASON_INVALID_UTF8: &str = "invalid_utf8";
pub(crate) const REASON_INVALID_UTF16: &str = "invalid_utf16";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Decoded {
    Text { text: String, encoding: &'static str },
    Unsupported { reason: &'static str },
}

pub(crate) fn decode(mut bytes: Vec<u8>) -> Decoded {
    // UTF-16 is only ever recognised by its BOM: guessing it from a pattern of
    // zero bytes is how a binary file ends up rendered as CJK.
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, u16::from_le_bytes, "utf-16le");
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, u16::from_be_bytes, "utf-16be");
    }
    let encoding = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        // The BOM is not part of the text: offsets on the wire count from the
        // first character a person sees.
        bytes.drain(..3);
        "utf-8-bom"
    } else {
        "utf-8"
    };
    // NUL is valid UTF-8 and still the mark of a binary file — the same test
    // git applies before it prints "Binary files differ".
    if bytes.contains(&0) {
        return Decoded::Unsupported { reason: REASON_BINARY };
    }
    match String::from_utf8(bytes) {
        Ok(text) => Decoded::Text { text, encoding },
        Err(_) => Decoded::Unsupported { reason: REASON_INVALID_UTF8 },
    }
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16, encoding: &'static str) -> Decoded {
    if !bytes.len().is_multiple_of(2) {
        return Decoded::Unsupported { reason: REASON_INVALID_UTF16 };
    }
    let units = bytes.chunks_exact(2).map(|pair| unit([pair[0], pair[1]]));
    let mut text = String::with_capacity(bytes.len() / 2);
    for decoded in char::decode_utf16(units) {
        match decoded {
            Ok('\0') => return Decoded::Unsupported { reason: REASON_BINARY },
            Ok(character) => text.push(character),
            Err(_) => return Decoded::Unsupported { reason: REASON_INVALID_UTF16 },
        }
    }
    Decoded::Text { text, encoding }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bytes: &[u8]) -> (String, &'static str) {
        match decode(bytes.to_vec()) {
            Decoded::Text { text, encoding } => (text, encoding),
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn utf8_with_and_without_a_bom() {
        assert_eq!(text("héllo\n".as_bytes()), ("héllo\n".to_string(), "utf-8"));
        assert_eq!(text(b"\xEF\xBB\xBFhi"), ("hi".to_string(), "utf-8-bom"));
        assert_eq!(text(b""), (String::new(), "utf-8"));
    }

    #[test]
    fn utf16_is_recognised_by_its_bom_in_both_byte_orders() {
        let le: Vec<u8> = [0xFF, 0xFE].into_iter().chain("añ𝄞\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let be: Vec<u8> = [0xFE, 0xFF].into_iter().chain("añ𝄞\n".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        assert_eq!(text(&le), ("añ𝄞\n".to_string(), "utf-16le"));
        assert_eq!(text(&be), ("añ𝄞\n".to_string(), "utf-16be"));
    }

    #[test]
    fn nothing_undecodable_is_substituted() {
        assert_eq!(decode(b"a\0b".to_vec()), Decoded::Unsupported { reason: REASON_BINARY });
        assert_eq!(decode(b"caf\xe9".to_vec()), Decoded::Unsupported { reason: REASON_INVALID_UTF8 });
        // An odd number of bytes, and a lone surrogate.
        assert_eq!(decode(b"\xFF\xFEa".to_vec()), Decoded::Unsupported { reason: REASON_INVALID_UTF16 });
        assert_eq!(decode(b"\xFF\xFE\x00\xD8".to_vec()), Decoded::Unsupported { reason: REASON_INVALID_UTF16 });
        // UTF-16 without a BOM is a file full of NULs, and says so.
        assert_eq!(decode(b"a\0b\0".to_vec()), Decoded::Unsupported { reason: REASON_BINARY });
    }
}
