//! The acceptance scenarios of TS8, by name.
//!
//! Each one replaces a bash script of a spike (`research/assembly`,
//! `research/remote`) or is new to the specification. A scenario that is not
//! written yet is still registered, with its steps spelled out: the list of
//! what acceptance will check should not depend on how much of the window
//! exists today — and `cargo xtask scenario <name>` on it fails, loudly,
//! instead of passing by absence.

mod planned;
mod traffic_baseline;
mod list;
mod drag;
mod dnd;
mod keys;
mod project_picker;
mod project_drag;
mod agent;
mod selftest;
mod smoke;
mod terminal;
mod window;
mod ownership;
mod commands;
mod config;
mod settings_ui;
mod settings;
mod settings_shell;
mod keymap_ui;
mod viewer_ui;
mod viewer_restore;
mod git_ui;
mod git_diff;
mod git_roots;
mod git_drafts;
mod markdown_ui;
mod markdown_load;

use crate::scenario::Stage;

pub struct Scenario {
    pub name: &'static str,
    /// Where it came from: a spike's script, or "new".
    pub source: &'static str,
    pub checks: &'static str,
    /// The acceptance lists it answers to.
    pub spec: &'static str,
    /// The steps, in order. For a written scenario this is documentation; for
    /// a planned one it is the whole content.
    pub plan: &'static [&'static str],
    /// `None`: planned, not written.
    pub run: Option<fn(&mut Stage)>,
    /// Whether it drives the application at all (`selftest` does not, so it
    /// needs no build).
    pub needs_app: bool,
}

pub const ALL: &[Scenario] = &[
    smoke::SCENARIO,
    drag::SCENARIO,
    dnd::SCENARIO,
    list::SCENARIO,
    project_picker::SCENARIO,
    project_drag::SCENARIO,
    agent::SCENARIO,
    window::SCENARIO,
    ownership::SCENARIO,
    commands::SCENARIO,
    config::SCENARIO,
    settings_ui::SCENARIO,
    keymap_ui::SCENARIO,
    viewer_ui::SCENARIO,
    viewer_restore::SCENARIO,
    git_ui::SCENARIO,
    git_diff::SCENARIO,
    git_roots::SCENARIO,
    git_drafts::SCENARIO,
    markdown_ui::SCENARIO,
    markdown_load::SCENARIO,
    traffic_baseline::TRAFFIC,
    traffic_baseline::SCENARIO,
    planned::MEASURE,
    terminal::SCENARIO,
    keys::SCENARIO,
    planned::VIEWING,
    settings::SCENARIO,
    settings_shell::SCENARIO,
    selftest::SCENARIO,
];

pub fn find(name: &str) -> Option<&'static Scenario> {
    ALL.iter().find(|scenario| scenario.name == name)
}

/// The shell every scenario pins: the login shell would bring the person's
/// own prompt and rc files into the screenshots.
pub const PLAIN_SHELL: &str = r#"{ "terminal": { "shell": "/bin/sh" } }"#;

#[cfg(test)]
mod tests {
    use super::*;

    /// TS8's table is the contract; a name dropped from the registry would
    /// otherwise go unnoticed until acceptance.
    #[test]
    fn every_scenario_of_the_specification_is_registered() {
        for name in [
            "smoke", "drag", "dnd", "list", "agent", "window", "traffic", "measure", "terminal", "keys", "viewing",
            "settings",
        ] {
            let scenario = find(name).unwrap_or_else(|| panic!("scenario {name} is not registered"));
            assert!(!scenario.plan.is_empty(), "scenario {name} has no steps");
        }
    }
}
