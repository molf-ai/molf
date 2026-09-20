//! S14: settings controls drive the real stores and daemon API.
use std::{fs, time::Duration};
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::{AppId, Stage, Window};

pub const SCENARIO: Scenario = Scenario {
    name: "settings-ui", source: "spec S14", checks: "search, local edit/reset, daemon edit, revision conflicts",
    spec: "settings.md S8–S14", plan: &[
        "open Settings and search by key",
        "edit a local value with comments preserved, then reset it",
        "reject an invalid value without writing it",
        "edit daemon-owned scrollback through the service",
    ], run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(5);
fn contains(stage: &Stage, file: &str, text: &str) -> bool {
    fs::read_to_string(stage.dirs().config.join(file)).is_ok_and(|s| s.contains(text))
}
fn run(stage: &mut Stage) {
    stage.write_config("daemon.json", PLAIN_SHELL);
    stage.write_config("settings.json", "{\n // Keep this note.\n \"terminal\": {\"font_size\": 13}\n}\n");
    let app = stage.launch("settings-app", &["--cwd", "/tmp"]);
    let window = stage.window_of(app, Duration::from_secs(30));
    exercise(stage, app, window);
}

pub(super) fn exercise(stage: &mut Stage, app: AppId, window: Window) {
    stage.focus(&window);
    stage.key("ctrl-,");
    stage.settle(500);
    stage.shot("settings-overview");
    stage.type_text("terminal.font_size");
    stage.settle(250);
    stage.shot("font-search");
    if let Some(frame) = stage.geometry(&window) {
        stage.click((frame.x + frame.width - 210, frame.y + 230), 1);
        stage.key("ctrl-a");
        stage.type_text("19");
        stage.key("enter");
        stage.wait_until("font size is saved from the control", SOON, |stage| contains(stage, "settings.json", "19"));
        stage.wait_until("the comment is preserved", SOON, |stage| contains(stage, "settings.json", "Keep this note."));
        stage.shot("font-edited");
        stage.click((frame.x + frame.width - 56, frame.y + 230), 1);
        stage.wait_until("Reset removes the override", SOON, |stage| !contains(stage, "settings.json", "font_size") && contains(stage, "settings.json", "Keep this note."));
        stage.click((frame.x + frame.width - 210, frame.y + 230), 1);
        stage.key("ctrl-a");
        stage.type_text("-1");
        stage.key("enter");
        stage.wait_until("invalid font size is not written", SOON, |stage| !contains(stage, "settings.json", "-1"));
        stage.shot("invalid-value");
        stage.key("ctrl-a");
        stage.type_text("21");
        stage.write_config("settings.json", "{\n // External edit.\n \"terminal\": {\"font_size\": 17}\n}\n");
        stage.settle(500);
        stage.key("enter");
        stage.wait_until("a stale draft does not overwrite the editor", SOON, |stage| contains(stage, "settings.json", "17") && !contains(stage, "settings.json", "21"));
        stage.shot("revision-conflict");
        stage.click((frame.x + 650, frame.y + 344), 1);
        stage.click((frame.x + frame.width - 210, frame.y + 230), 1);
        stage.key("ctrl-a");
        stage.type_text("22");
        stage.key("enter");
        stage.wait_until("discard reloads the revision for a new edit", SOON, |stage| contains(stage, "settings.json", "22"));
        stage.click((frame.x + 500, frame.y + 96), 1);
        stage.key("ctrl-a");
        stage.type_text("terminal.scrollback");
        stage.settle(250);
        stage.shot("daemon-setting");
        stage.click((frame.x + frame.width - 210, frame.y + 230), 1);
        stage.key("ctrl-a");
        stage.type_text("4321");
        stage.key("enter");
        stage.wait_until("daemon scrollback is saved through the API", SOON, |stage| contains(stage, "daemon.json", "4321"));
        stage.shot("daemon-edited");
        stage.click((frame.x + frame.width - 56, frame.y + 230), 1);
        stage.wait_until("daemon Reset removes the override", SOON, |stage| !contains(stage, "daemon.json", "scrollback"));
        stage.click((frame.x + 500, frame.y + 96), 1);
        stage.key("ctrl-a");
        stage.type_text("files.show_hidden");
        stage.settle(250);
        stage.click((frame.x + frame.width - 320, frame.y + 230), 1);
        stage.wait_until("the toggle writes its value immediately", SOON, |stage| contains(stage, "settings.json", "false"));
        stage.click((frame.x + 500, frame.y + 96), 1);
        stage.key("ctrl-a");
        let daemon_before_theme = fs::read(stage.dirs().config.join("daemon.json")).unwrap();
        stage.type_text("appearance.mode");
        stage.settle(250);
        stage.click((frame.x + frame.width - 210, frame.y + 230), 1);
        stage.key("down");
        stage.key("down");
        stage.key("down");
        stage.key("enter");
        stage.wait_until("the menu saves dark mode", SOON, |stage| contains(stage, "settings.json", "dark"));
        stage.shot("dark-mode");
        stage.expect("theme changes do not rewrite daemon settings", fs::read(stage.dirs().config.join("daemon.json")).is_ok_and(|bytes| bytes == daemon_before_theme));
        stage.click((frame.x + 500, frame.y + 96), 1);
        stage.key("ctrl-a");
        stage.type_text("terminal.scrollback");
        stage.key("ctrl-shift-n");
        stage.wait_until("Settings detaches as a normal tab", SOON, |stage| stage.windows_of(app).len() == 2);
        if let Some(detached) = stage.windows_of(app).into_iter().find(|other| *other != window) {
            stage.focus(&detached);
            if let Some(frame) = stage.geometry(&detached) {
                stage.click((frame.x + frame.width - 210, frame.y + 230), 1);
                stage.key("ctrl-a");
                stage.type_text("5432");
                stage.key("enter");
                stage.wait_until("the detached tab still edits daemon settings", SOON, |stage| contains(stage, "daemon.json", "5432"));
                stage.shot("detached-settings");
                stage.key("ctrl-w");
                stage.wait_until("Ctrl+W closes Settings with an input focused", SOON, |stage| stage.windows_of(app).len() == 1);
            }
        }
    }
}
