//! Settings: two files, two owners, one way of reading and writing them.
//!
//! `settings.json` belongs to the window and `daemon.json` to the daemon (S1);
//! each is a JSONC file a person edits, layered over defaults embedded in the
//! binary (S2). This crate is everything both owners need and nothing either
//! of them draws: it has no GPUI in it, and the daemon links it as is.
//!
//! Two decisions shape the rest, and both differ from Zed on purpose.
//!
//! **Merging happens on JSON, typing after the merge.** Zed merges a typed
//! tree of `Option` fields (`settings_content/src/merge_from.rs`). Merging
//! values keeps keys this build does not know (S5) without a field for them,
//! and lets a bad key be repaired *in the merged tree* — replaced by its last
//! valid value — before the type ever sees it.
//!
//! **A broken file changes nothing (S7).** The research spike dropped a layer
//! that failed to parse and carried on with the defaults, which on a live
//! config means one missing comma resets the font, the theme and the keys at
//! once. Here the last valid configuration stays until the file parses again.

pub mod daemon;
pub mod document;
mod edit;
mod file;
pub mod gui;
mod load;
pub mod problem;
pub mod schema;
mod store;
mod tree;
pub mod values;
#[cfg(feature = "watch")]
pub mod watch;

pub use daemon::DaemonSettings;
pub use document::Document;
pub use edit::Edit;
pub use file::{Content, ReplaceError, Revision, replace};
pub use gui::GuiSettings;
pub use load::{Snapshot, Source};
pub use problem::{Place, Problem, ProblemKind};
pub use store::{ApplyError, EditJob, Store, Written, new_file};
#[cfg(feature = "watch")]
pub use watch::Watch;
