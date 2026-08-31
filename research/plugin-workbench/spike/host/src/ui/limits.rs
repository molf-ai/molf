//! Caps.
//!
//! The numbers here are not "just in case", they are the boundary past which
//! behaviour stops being predictable. Each one comes with what happens when
//! something tries to exceed it: silently truncating is not allowed — the
//! plugin has to learn that its snapshot was not shown, otherwise it will fix
//! the wrong thing.

/// The cap on nodes in a snapshot. Not for the sake of memory but for the sake
/// of time: the tree is replayed every frame, and its size is the frame
/// budget.
pub const MAX_NODES: usize = 2_000;

/// Nesting depth. It protects parsing from a tree assembled to bring the host
/// down by recursion.
pub const MAX_DEPTH: usize = 24;

/// How much time a plugin is given for one call before it is considered hung.
/// The number comes from VSCode: they call an extension "unresponsive" after
/// three seconds.
pub const UNRESPONSIVE_MS: u64 = 3_000;

/// How many crashes in a row to tolerate before giving up on restarting the
/// plugin automatically. Also a VSCode number.
pub const CRASHES_BEFORE_GIVING_UP: u32 = 3;

/// A snapshot validation error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitError {
    TooManyNodes { got: usize },
    TooDeep { got: usize },
}

impl std::fmt::Display for LimitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LimitError::TooManyNodes { got } => {
                write!(f, "{got} nodes, cap is {MAX_NODES}")
            }
            LimitError::TooDeep { got } => {
                write!(f, "depth {got}, cap is {MAX_DEPTH}")
            }
        }
    }
}

impl std::error::Error for LimitError {}
