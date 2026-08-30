//! The manifest: everything known about a plugin before a single one of its
//! instructions has been executed.
//!
//! This is where the **contribution tier** lives — the cheapest and the most
//! dependable part of the extension system. An icon in the side strip, a
//! panel, a command, a shortcut: these are data. They are parsed at install
//! time, shown in the settings, rebound and switched off by the user, and none
//! of that requires the plugin's code to have started at all. A plugin that
//! failed to start is still visible and still switchable — it does not
//! "disappear together with its button".
//!
//! Permissions live here for the same reason: consent is asked for before the
//! first run, not at the moment the plugin is already doing something.

use serde::{Deserialize, Serialize};

use crate::node::Icon;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// The id by which the user's settings refer to this plugin.
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The module file next to the manifest.
    pub entry: String,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub contributes: Contributes,
}

/// A permission. A closed list: a permission missing from this enum cannot be
/// asked for, because there is nothing to carry it out with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Permission {
    /// Running programs. With a list — "git", not "anything".
    ProcessRun { programs: Vec<String> },
}

impl Permission {
    /// How to show the permission to a human. The text is written by the host,
    /// not by the plugin: a description of a permission composed by the one
    /// asking for it is not a description.
    pub fn describe(&self) -> String {
        match self {
            Permission::ProcessRun { programs } => {
                format!("run programs: {}", programs.join(", "))
            }
        }
    }
}

/// Where the plugin puts its own things.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Contributes {
    #[serde(default)]
    pub views: Vec<ViewContribution>,
    #[serde(default)]
    pub commands: Vec<CommandContribution>,
}

/// A panel with an icon in the side strip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewContribution {
    pub id: String,
    pub title: String,
    pub icon: Icon,
    /// The default side. The user can change it — hence "default".
    #[serde(default)]
    pub dock: Dock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Dock {
    #[default]
    Left,
    Right,
}

/// A command: it lands in the palette and can be given a shortcut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandContribution {
    pub id: String,
    pub title: String,
    /// The author's suggestion, not an order: the key map belongs to the user,
    /// and a conflict is resolved in the user's favour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_key: Option<String>,
}
