//! Paths on the wire.
//!
//! A path is bytes, not text: a folder name need not be UTF-8, and a cwd that
//! round-trips through a lossy string names a folder that does not exist
//! (A11). So a path travels as a plain string when it is valid UTF-8
//! — which keeps captures readable and costs nothing — and as raw bytes only
//! when it is not.
//!
//! The bytes are the system's own encoding of a name: raw bytes on Unix,
//! WTF-8 on Windows, where a name is UTF-16 that need not pair its
//! surrogates. Each side reads them back as best it can; a name in the
//! other system's encoding is only ever shown, never opened.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct WirePath(pub PathBuf);

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Repr {
    Text(String),
    Bytes {
        #[serde(with = "serde_bytes")]
        b: Vec<u8>,
    },
}

impl WirePath {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.as_os_str().is_empty()
    }

    /// For showing to a person. Never for a file operation.
    pub fn display(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }

    /// For showing to a person, from `~` when it is under `home` — the home
    /// of the daemon the path came from, not of whoever shows it: on a
    /// phone the two differ. The path itself stays whole on the wire.
    pub fn display_from(&self, home: Option<&Path>) -> String {
        match home.map(|home| self.0.strip_prefix(home)) {
            Some(Ok(rest)) if rest.as_os_str().is_empty() => "~".to_string(),
            Some(Ok(rest)) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.to_string_lossy()),
            _ => self.display(),
        }
    }
}

impl From<PathBuf> for WirePath {
    fn from(path: PathBuf) -> Self {
        Self(path)
    }
}

impl From<&Path> for WirePath {
    fn from(path: &Path) -> Self {
        Self(path.to_path_buf())
    }
}

impl From<&str> for WirePath {
    fn from(path: &str) -> Self {
        Self(PathBuf::from(path))
    }
}

impl From<WirePath> for PathBuf {
    fn from(path: WirePath) -> Self {
        path.0
    }
}

impl Serialize for WirePath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let repr = match self.0.to_str() {
            Some(text) => Repr::Text(text.to_string()),
            None => Repr::Bytes { b: self.0.as_os_str().as_encoded_bytes().to_vec() },
        };
        repr.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for WirePath {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Repr::deserialize(deserializer)? {
            Repr::Text(text) => Self(PathBuf::from(text)),
            Repr::Bytes { b } => Self(PathBuf::from(from_bytes(b))),
        })
    }
}

#[cfg(unix)]
fn from_bytes(bytes: Vec<u8>) -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(bytes)
}

/// WTF-8 back to UTF-16: UTF-8 that may also encode a lone surrogate. A
/// byte that is neither — a Unix name that is not UTF-8 — becomes U+FFFD.
#[cfg(windows)]
fn from_bytes(bytes: Vec<u8>) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    let mut units = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let lead = bytes[at];
        let (len, min) = match lead {
            0x00..=0x7f => (1, 0),
            0xc2..=0xdf => (2, 0x80),
            0xe0..=0xef => (3, 0x800),
            0xf0..=0xf4 => (4, 0x10000),
            _ => (0, 0),
        };
        let tail = bytes.get(at + 1..at + len.max(1)).unwrap_or_default();
        if len == 0 || tail.len() != len - 1 || tail.iter().any(|b| b & 0xc0 != 0x80) {
            units.push(0xfffd);
            at += 1;
            continue;
        }
        let mask = [0x7f, 0x1f, 0x0f, 0x07][len - 1];
        let point = tail.iter().fold(u32::from(lead & mask), |point, b| (point << 6) | u32::from(b & 0x3f));
        if point < min || point > 0x10ffff {
            units.push(0xfffd);
            at += 1;
            continue;
        }
        let mut pair = [0u16; 2];
        match char::from_u32(point) {
            Some(c) => units.extend_from_slice(c.encode_utf16(&mut pair)),
            // A surrogate on its own: what WTF-8 exists to carry.
            None => units.push(point as u16),
        }
        at += len;
    }
    OsString::from_wide(&units)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Encoding;

    #[cfg(unix)]
    fn odd_name() -> OsString {
        std::os::unix::ffi::OsStringExt::from_vec(b"caf\xe9/\xff.txt".to_vec())
    }

    #[cfg(windows)]
    fn odd_name() -> OsString {
        // "caf", a lone high surrogate, "\x.txt".
        std::os::windows::ffi::OsStringExt::from_wide(&[0x63, 0x61, 0x66, 0xd800, 0x5c, 0x78, 0x2e, 0x74, 0x78, 0x74])
    }

    #[test]
    fn a_name_that_is_not_utf8_survives_both_encodings_byte_for_byte() {
        let odd = WirePath(PathBuf::from(odd_name()));
        let plain = WirePath::from("src/main.rs");
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            for path in [&odd, &plain] {
                let bytes = encoding.encode(path).unwrap();
                let back: WirePath = encoding.decode(&bytes).unwrap();
                assert_eq!(&back, path, "{}", encoding.name());
            }
        }
        assert_eq!(serde_json::to_string(&plain).unwrap(), "\"src/main.rs\"");
    }

    #[test]
    fn a_folder_under_home_is_shown_from_the_tilde() {
        // Paths as this system writes them: the rest after `~` keeps the
        // separators it came with.
        #[cfg(unix)]
        let (ada, under, adam) = ("/home/ada", "/home/ada/src/molf", "/home/adam");
        #[cfg(windows)]
        let (ada, under, adam) = (r"C:\Users\ada", r"C:\Users\ada\src\molf", r"C:\Users\adam");
        let home = Some(Path::new(ada));
        let shown = |path: &str, home| WirePath::from(path).display_from(home);
        assert_eq!(shown(ada, home), "~");
        assert_eq!(shown(under, home), format!("~{0}src{0}molf", std::path::MAIN_SEPARATOR));
        // A prefix of the name is not a parent folder.
        assert_eq!(shown(adam, home), adam);
        assert_eq!(shown(under, None), under);
    }
}
