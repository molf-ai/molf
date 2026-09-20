//! TS8: both editors share a live workspace and preserve their file ownership.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use std::{fs, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "settings", source: "spec TS8/S14/K13", checks: "settings and keymap editors in one live workspace",
    spec: "settings.md acceptance and keymap.md acceptance 3, 7", plan: &[
        "edit and reset local and daemon settings, preserving comments",
        "reject stale drafts and keep theme writes out of daemon settings",
        "detach Settings and edit through the same daemon",
        "record, conflict, reset and reload keybindings without restarting",
    ], run: Some(run), needs_app: true,
};
fn run(stage: &mut Stage) {
    stage.write_config("daemon.json", PLAIN_SHELL);
    stage.write_config("settings.json", "{\n // Keep this note.\n \"terminal\": {\"font_size\": 13}\n}\n");
    stage.write_config("keymap.json", "{\n // Keep this note.\n \"bindings\": []\n}\n");
    let app = stage.launch("settings-integrated", &["--cwd", "/tmp"]);
    let window = stage.window_of(app, Duration::from_secs(30));
    super::settings_ui::exercise(stage, app, window.clone());
    let daemon = fs::read(stage.dirs().config.join("daemon.json")).unwrap();
    let local = fs::read(stage.dirs().config.join("settings.json")).unwrap();
    let sessions = stage.session_infos();
    super::keymap_ui::exercise(stage, window);
    stage.expect("keymap editing leaves both settings files byte-for-byte intact", fs::read(stage.dirs().config.join("daemon.json")).is_ok_and(|bytes| bytes == daemon) && fs::read(stage.dirs().config.join("settings.json")).is_ok_and(|bytes| bytes == local));
    let after = stage.session_infos();
    stage.expect("both editors preserve the original shell", sessions.len() == 1 && after.iter().any(|s| s.id == sessions[0].id && s.incarnation == sessions[0].incarnation && s.lifecycle.is_running()));
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, Duration::from_secs(8));
}
