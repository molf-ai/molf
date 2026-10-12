//! The working directory a program reports (OSC 7, OSC 9;9, OSC 1337), as
//! bytes, and whether it names a folder on this machine.

use std::{ffi::OsString, os::unix::ffi::OsStringExt, path::PathBuf};

/// A folder a program reported, and the machine it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// As written in the address; `None` for a bare path, which names no
    /// machine and is taken as this one.
    pub host: Option<String>,
    pub path: PathBuf,
}

impl Location {
    /// The path, if it is a path on this machine.
    pub fn here(self) -> Option<PathBuf> {
        self.host.as_deref().is_none_or(molf_platform::system::is_this_machine).then_some(self.path)
    }
}

/// OSC 7 carries a URI, OSC 9;9 and OSC 1337 a bare path. The URI is
/// `file://host/path` from most shell integrations and
/// `kitty-shell-cwd://host/path` from kitty's, which chose its own scheme so
/// that terminals mishandling `file://` hosts would ignore it. Any
/// `scheme://host/path` is read the same way. Which machine the host is, is
/// [`Location::here`]'s question, not the decoder's.
///
/// Bytes throughout: a directory name need not be UTF-8, and neither is
/// what a program sends obliged to be well formed.
pub fn decode_pwd(raw: &[u8]) -> Option<Location> {
    if raw.is_empty() {
        return None;
    }
    let (host, path) = match uri_rest(raw) {
        Some(rest) => {
            let slash = rest.iter().position(|&b| b == b'/')?;
            // A host that is not UTF-8 matches no name and stays foreign.
            let host = String::from_utf8_lossy(&percent_decode(&rest[..slash])).into_owned();
            (Some(host), percent_decode(&rest[slash..]))
        }
        None => (None, raw.to_vec()),
    };
    Some(Location { host, path: PathBuf::from(OsString::from_vec(path)) })
}

/// What follows `scheme://`, if `raw` starts with one.
fn uri_rest(raw: &[u8]) -> Option<&[u8]> {
    let at = raw.windows(3).position(|window| window == b"://")?;
    let scheme = &raw[..at];
    let valid =
        !scheme.is_empty() && scheme.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    valid.then(|| &raw[at + 3..])
}

/// `%XX` becomes the byte it names; a `%` not followed by two hex digits
/// stays as it is.
fn percent_decode(text: &[u8]) -> Vec<u8> {
    let hex = |at: usize| text.get(at).and_then(|&b| (b as char).to_digit(16));
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'%'
            && let (Some(high), Some(low)) = (hex(i + 1), hex(i + 2))
        {
            out.push((high * 16 + low) as u8);
            i += 3;
            continue;
        }
        out.push(text[i]);
        i += 1;
    }
    out
}
