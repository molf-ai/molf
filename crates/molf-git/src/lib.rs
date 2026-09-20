//! The built-in git service of the daemon (G). No GPUI, no window.
//!
//! It runs `git` and links no git library: what the person's own git would
//! do — their config, their filters, their hooks, their signing — is what
//! happens here, and a repository format this build has never heard of works
//! the day their git learns it. Every command goes by argv without a shell,
//! with literal pathspecs and `-z`, and a name that is not UTF-8 stays bytes
//! from `status` to `update-index`.
//!
//! What a client hears is codes and data. No sentence in this crate is meant
//! for a person's eyes except `CallError::message`, which is a diagnostic for
//! a details view — mostly git's and the hooks' own output.

// `CallError` is the wire's error and the shape the daemon asked these functions
// to return. Every path that produces one has just run a process or is about
// to refuse to; the bytes moved with the `Err` are not what costs here, and a
// `Box` at each of thirty signatures would only be noise around that fact.
#![allow(clippy::result_large_err)]

mod layout;
mod mutate;
mod porcelain;
mod run;
mod service;

pub use mutate::content_hash;
pub use service::{CommitRequest, Expected, GitEvent, GitPolicy, GitService, GitSink, GitStats, StageRequest, WatchId};

/// Repository identity and index version used to bind a document to its base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewBase {
    pub identity: String,
    pub index_version: String,
    pub head: Option<String>,
}

pub fn review_base(root: &std::path::Path) -> Result<ReviewBase, molf_proto::CallError> {
    let layout = layout::layout(root).map_err(|problem| problem.error())?;
    let git = run::Git::new(root, std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)));
    Ok(ReviewBase { identity: layout.identity, index_version: layout::index_version(&layout.git_dir), head: mutate::head(&git)? })
}
