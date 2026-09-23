//! A file a person edits, seen as content with a name for that content.
//!
//! The revision is what makes "the interface and an editor change one file at
//! the same moment" safe (S9, PR17): an edit names the content it was made
//! against, and is applied only if the file still holds exactly that.

use std::{fs, io, path::Path};

use molf_platform::atomic;
use sha2::{Digest, Sha256};

/// A name for what a file holds at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Revision {
    /// No file. Not the digest of an empty text: an absent file and an empty
    /// one are different states — the first gets a `$schema` line when it is
    /// created, the second is the person's.
    Absent,
    /// The file exists and cannot be read. No edit can be made against it,
    /// and two unreadable states in a row are one state.
    Unreadable,
    /// SHA-256 of the text. Cryptographic on purpose: a collision here is an
    /// editor's text overwritten without a conflict.
    Text([u8; 32]),
}

impl Revision {
    pub fn of(text: &str) -> Revision {
        Revision::Text(Sha256::digest(text.as_bytes()).into())
    }
}

/// What is on disk at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// No file. Not an error: the layer is simply empty (S2).
    Absent,
    Text(String),
    /// The file is there and could not be read (permissions, not UTF-8). The
    /// string is the system's own words, for a developer and shown verbatim;
    /// never parsed.
    Unreadable(String),
}

impl Content {
    pub fn read(path: &Path) -> Content {
        match fs::read(path) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => Content::Text(text),
                Err(error) => Content::Unreadable(error.to_string()),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Content::Absent,
            Err(error) => Content::Unreadable(error.to_string()),
        }
    }

    pub fn revision(&self) -> Revision {
        match self {
            Content::Absent => Revision::Absent,
            Content::Text(text) => Revision::of(text),
            Content::Unreadable(_) => Revision::Unreadable,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Content::Text(text) => Some(text),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(crate) enum ReplaceError<E> {
    /// The file is not what the edit was made against. Carries what it is now.
    Conflict(Content),
    /// The transformation refused; nothing was written.
    Rejected(E),
    /// Nothing was written, or the write did not complete. Never a success.
    Io(io::Error),
}

/// The write ritual (S9, S10): re-read the file, check it is still the
/// revision the edit was made against, transform the text, write atomically.
///
/// `transform` gets `None` for an absent file and returns the whole new text.
/// Returns the content now on disk.
///
/// Between the re-read and the rename there is still a window a few
/// microseconds wide in which an editor's save would be lost; closing it needs
/// a lock every editor honours, and none exists.
pub(crate) fn replace<E>(
    path: &Path,
    expected: Revision,
    transform: impl FnOnce(Option<&str>) -> Result<String, E>,
) -> Result<Content, ReplaceError<E>> {
    let current = Content::read(path);
    if current.revision() != expected {
        return Err(ReplaceError::Conflict(current));
    }
    if let Content::Unreadable(reason) = &current {
        return Err(ReplaceError::Io(io::Error::other(reason.clone())));
    }

    let text = transform(current.text()).map_err(ReplaceError::Rejected)?;
    if current.text() == Some(text.as_str()) {
        return Ok(current);
    }
    atomic::write(path, text.as_bytes()).map_err(ReplaceError::Io)?;
    Ok(Content::Text(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_name_content() {
        assert_eq!(Revision::of("a"), Revision::of("a"));
        assert_ne!(Revision::of("a"), Revision::of("a "));
        assert_ne!(Revision::of(""), Revision::Absent);
    }

    #[test]
    fn replace_refuses_a_moved_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("f.json");
        fs::write(&path, "one").unwrap();
        let seen = Revision::of("one");
        fs::write(&path, "two").unwrap();

        let result = replace::<()>(&path, seen, |_| Ok("three".to_string()));
        assert!(
            matches!(result, Err(ReplaceError::Conflict(Content::Text(text))) if text == "two")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");

        let written = replace::<()>(&path, Revision::of("two"), |_| Ok("three".to_string()));
        assert_eq!(written.unwrap(), Content::Text("three".to_string()));
    }
}
