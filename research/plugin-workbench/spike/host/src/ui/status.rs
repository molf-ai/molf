//! The plugin's contribution to the status bar.

use super::node::{Icon, Tone};

/// The plugin's line in the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusItem {
    pub text: String,
    pub icon: Option<super::node::Icon>,
    pub tone: Tone,
    /// The command to run when it is clicked.
    pub action: Option<String>,
}

