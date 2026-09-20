//! Files, diffs and directories as the daemon serves them (V, PR11).
//!
//! The client never reads a daemon path itself: what it shows is what came
//! over this wire, with a revision on it, so a late answer about one document
//! can never be painted into another.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{error::CallError, git::Observation, path::WirePath};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiffSide {
    /// HEAD ↔ index.
    Staged,
    /// index ↔ working tree.
    Changes,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DocumentSource {
    /// A working file under a root the person opened (V11). The daemon checks
    /// that `path` stays inside `root`; an absolute path does not get around
    /// it (V12).
    File { root: WirePath, path: WirePath },
    Diff {
        /// The worktree.
        root: WirePath,
        path: WirePath,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        orig_path: Option<WirePath>,
        side: DiffSide,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DocumentStatus {
    #[default]
    Loading,
    Ready,
    /// The last good body stays on screen; a re-read is due or failed.
    Stale,
    Missing,
    /// Binary or undecodable: the reason and metadata, never silent mojibake.
    Unsupported,
    TooLarge,
    Error,
    #[serde(other)]
    Unknown,
}

/// A highlighted range: byte offsets into the text, and an index into the
/// body's `kinds`. Positional, because a large file has tens of thousands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Highlight(pub u32, pub u32, pub u16);

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct TextBody {
    pub text: String,
    /// `utf-8`, `utf-8-bom`, `utf-16le`…
    #[serde(default)]
    pub encoding: String,
    /// Capture names the ranges point into: `keyword`, `string`, `comment`…
    /// The theme maps names to colours on the client (V6).
    #[serde(default)]
    pub kinds: Vec<String>,
    #[serde(default)]
    pub highlights: Vec<Highlight>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiffSideLabel {
    Head,
    Index,
    Worktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiffSideBody {
    pub label: DiffSideLabel,
    /// Blob id, or a content hash for the working file. Both sides of one
    /// revision were read against one base (V3).
    #[serde(default)]
    pub version: String,
    /// The file does not exist on this side: added, deleted or untracked.
    #[serde(default)]
    pub absent: bool,
    #[serde(default)]
    pub binary: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub text: Option<TextBody>,
}

/// `(tag, old_start, old_len, new_start, new_len)` in lines; tag 0 equal,
/// 1 delete, 2 insert, 3 replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiffOp(pub u8, pub u32, pub u32, pub u32, pub u32);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "body", rename_all = "snake_case")]
pub enum DocumentBody {
    Text(TextBody),
    Diff {
        old: DiffSideBody,
        new: DiffSideBody,
        #[serde(default)]
        ops: Vec<DiffOp>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DocumentMutation {
    pub identity: String,
    pub paths: Vec<WirePath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct DocumentState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutation: Option<DocumentMutation>,
    pub document: u64,
    /// Grows with every published change of this document.
    pub revision: u64,
    #[serde(default)]
    pub status: DocumentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CallError>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub observation: Observation,
    /// Absent means "keep the body you have": that is what `Stale`, and an
    /// error after a good read, look like.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<DocumentBody>,
}

// ---------------------------------------------------------------- directories

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Directory,
    /// A device, socket or FIFO: listed, never read (V12).
    Special,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DirEntry {
    pub name: WirePath,
    /// Of the target, for a symlink.
    pub kind: EntryKind,
    #[serde(default, skip_serializing_if = "is_false")]
    pub symlink: bool,
    /// The link leads out of the root: shown, not followed (V12).
    #[serde(default, skip_serializing_if = "is_false")]
    pub outside_root: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub broken: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DirectoryStatus {
    #[default]
    Ready,
    Missing,
    PermissionDenied,
    NotDirectory,
    Error,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct DirectoryListing {
    pub root: WirePath,
    pub path: WirePath,
    pub request: u64,
    /// Identifies the state of the directory the portions were cut from. A
    /// continuation against another revision is refused as `stale`, never
    /// glued on (V12).
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub status: DirectoryStatus,
    /// Folders first, then by name.
    #[serde(default)]
    pub entries: Vec<DirEntry>,
    /// More to come: pass this back as `continuation`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}
