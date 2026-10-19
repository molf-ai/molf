//! A file of a session's host, read for a window (D449): a Markdown file a
//! terminal names, shown in a panel beside it. The file is on the session's
//! host — a server a network away, as often as not — and the window can
//! open nothing there itself; the daemon reads it as the session's user and
//! sends the text.
//!
//! Text only, and only so much of it: the reply travels on the connection
//! that carries the keystrokes, and everything behind it waits while it
//! does.

use serde::{Deserialize, Serialize};

use crate::WirePath;

/// The most a file read may hold. A Markdown file is kilobytes; one of
/// megabytes is a log or a dump, read in an editor, and over a slow link
/// it would hold the connection's keystrokes for seconds.
pub const READ_FILE_MAX: u64 = 2 * 1024 * 1024;

/// The text of a file (`ReadFile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileText {
    /// Where the file is on the session's host: absolute, with `~`, `.`,
    /// `..` and links resolved. What a relative link inside it is read
    /// against.
    pub path: WirePath,
    pub text: String,
}

/// Why `ReadFile` read nothing. Codes and data; the words are the client's.
/// `path` is the one asked for, resolved against the session's folder as
/// far as that went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum FileFailure {
    /// Nothing is there.
    NotFound { path: WirePath },
    /// Something other than a file is there: a folder, a pipe, a device.
    /// A pipe would never end a read, a device might not either.
    NotAFile { path: WirePath },
    /// More than [`READ_FILE_MAX`] bytes.
    TooLarge { path: WirePath, size: u64 },
    /// Not UTF-8 text.
    NotText { path: WirePath },
    /// The system said no or failed — permission, I/O — in its words.
    Unreadable { path: WirePath, said: String },
}

impl FileFailure {
    pub fn path(&self) -> &WirePath {
        match self {
            FileFailure::NotFound { path }
            | FileFailure::NotAFile { path }
            | FileFailure::TooLarge { path, .. }
            | FileFailure::NotText { path }
            | FileFailure::Unreadable { path, .. } => path,
        }
    }
}
