//! Read-only documents, diffs and directory listings served by the daemon (V).
//!
//! The window never reads a path of the daemon's host: it opens a document
//! here and is sent its states — text with semantic ranges, or the two sides
//! of a diff with their versions — each under a revision, and again whenever
//! the file or the git base behind it changes (V3, V4). Nothing here knows
//! connections, the layout or GPUI, nothing produces a sentence for a person
//! (codes and data only), and nothing depends on an agent or its hooks: a
//! shell, an editor and a harness all reach a document the same way, through
//! the file system and `molf_watch`.
//!
//! - `service` — what is open, when it is read again, what is published;
//! - `read`, `file`, `decode`, `diff`, `git` — one read of one source;
//! - `paths` — the root boundary and the directories to observe;
//! - `language`, `highlight` — the registry and the tree-sitter grammars (V6);
//! - `directory` — listings for Files (V11, V12);
//! - `pool`, `policy` — the workers, and the few numbers with their reasons.

// The error of every call here is the wire's `CallError`, by the contract with
// the daemon's server; its size is `molf-proto`'s to decide, not this crate's.
#![allow(clippy::result_large_err)]

mod decode;
mod diff;
mod directory;
mod file;
mod git;
mod highlight;
mod language;
mod paths;
mod policy;
mod pool;
mod read;
mod service;

#[cfg(test)]
mod tests;

pub use directory::{PORTION, continuation_revision};
pub use policy::DocPolicy;
pub use service::{Captured, DocKey, DocSink, Documents};
