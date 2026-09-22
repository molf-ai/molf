//! A file a person edits, seen as content with a name for that content.
//!
//! The revision is what makes "the interface and an editor change one file at
//! the same moment" safe (S9, PR17): an edit names the content it was made
//! against, and is applied only if the file still holds exactly that.

use std::{fs, io, path::Path};

use sha2::{Digest, Sha256};

use crate::atomic;

/// The revision of a file that does not exist. A word rather than the hash of
/// an empty string: an absent file and an empty one are different states — the
/// first gets a `$schema` line when it is created, the second is the person's.
pub const ABSENT: &str = "absent";

/// The revision of a file that exists and cannot be read. No edit can be made
/// against it, and two unreadable states in a row are one state.
pub const UNREADABLE: &str = "unreadable";

/// What is on disk at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// No file. Not an error: the layer is simply empty (S2).
    Absent,
    Text(String),
    /// The file is there and could not be read (permissions, not UTF-8). The
    /// string is a diagnostic for a developer, not a message for display (L5).
    Unreadable(String),
}

impl Content {
    pub fn read(path: &Path) -> Content {
        match fs::read(path) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => Content::Text(text),
                Err(_) => Content::Unreadable("the file is not valid UTF-8".to_string()),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Content::Absent,
            Err(error) => Content::Unreadable(error.to_string()),
        }
    }

    pub fn revision(&self) -> String {
        match self {
            Content::Absent => ABSENT.to_string(),
            Content::Text(text) => revision_of(text),
            Content::Unreadable(_) => UNREADABLE.to_string(),
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Content::Text(text) => Some(text),
            _ => None,
        }
    }
}

/// A name for this exact text. Cryptographic on purpose: a collision here is
/// an editor's unsaved-elsewhere text overwritten without a conflict.
pub fn revision_of(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    let mut revision = String::with_capacity(7 + 64);
    revision.push_str("sha256:");
    for byte in digest {
        revision.push_str(&format!("{byte:02x}"));
    }
    revision
}

#[derive(Debug)]
pub enum ReplaceError<E> {
    /// The file is not what the edit was made against. Carries what it is now.
    Conflict(Content),
    /// The transformation refused; nothing was written.
    Rejected(E),
    /// Nothing was written, or the write did not complete. Never a success.
    Io(io::Error),
}

/// The write ritual shared by settings and the keymap (S9, S10): re-read the
/// file, check it is still the revision the edit was made against, transform
/// the text, write atomically.
///
/// `transform` gets `None` for an absent file and returns the whole new text,
/// or `Ok(None)` when there is nothing to write. Returns the content now on
/// disk.
///
/// Between the re-read and the rename there is still a window a few
/// microseconds wide in which an editor's save would be lost; closing it needs
/// a lock every editor honours, and none exists.
pub fn replace<E>(
    path: &Path,
    expected_revision: &str,
    transform: impl FnOnce(Option<&str>) -> Result<Option<String>, E>,
) -> Result<Content, ReplaceError<E>> {
    let current = Content::read(path);
    if current.revision() != expected_revision {
        return Err(ReplaceError::Conflict(current));
    }
    if let Content::Unreadable(reason) = &current {
        return Err(ReplaceError::Io(io::Error::other(reason.clone())));
    }

    match transform(current.text()).map_err(ReplaceError::Rejected)? {
        Some(text) if current.text() != Some(text.as_str()) => {
            atomic::write(path, text.as_bytes()).map_err(ReplaceError::Io)?;
            Ok(Content::Text(text))
        }
        _ => Ok(current),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_name_content() {
        assert_eq!(revision_of("a"), revision_of("a"));
        assert_ne!(revision_of("a"), revision_of("a "));
        assert_ne!(revision_of(""), ABSENT);
    }

    #[test]
    fn replace_refuses_a_moved_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("f.json");
        fs::write(&path, "one").unwrap();
        let seen = revision_of("one");
        fs::write(&path, "two").unwrap();

        let result = replace::<()>(&path, &seen, |_| Ok(Some("three".to_string())));
        assert!(
            matches!(result, Err(ReplaceError::Conflict(Content::Text(text))) if text == "two")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");

        let written = replace::<()>(&path, &revision_of("two"), |_| {
            Ok(Some("three".to_string()))
        });
        assert_eq!(written.unwrap(), Content::Text("three".to_string()));
    }
}
