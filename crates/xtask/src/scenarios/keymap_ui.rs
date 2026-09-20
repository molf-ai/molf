//! K13 acceptance through native controls and the running daemon.
use std::{fs, time::Duration};
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::{Stage, Window};
pub const SCENARIO: Scenario = Scenario {
    name: "keymap-ui", source: "spec K13", checks: "record, rebind, conflicts, unbind and reset",
    spec: "keymap.md K13", plan: &[
        "record a shortcut without executing it and preserve file comments",
        "the changed binding works and its default is disabled",
        "show conflicting bindings and reset without destroying the other command",
        "Escape cancels recording without writing",
    ], run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(5);
fn contains(stage: &Stage, text: &str) -> bool {
    fs::read_to_string(stage.dirs().config.join("keymap.json")).is_ok_and(|s| s.contains(text))
}
fn run(stage: &mut Stage) {
    stage.write_config("daemon.json", PLAIN_SHELL);
    stage.write_config("keymap.json", "{\n // Keep this note.\n \"bindings\": []\n}\n");
    let app = stage.launch("keymap-app", &["--cwd", "/tmp"]);
    let window = stage.window_of(app, Duration::from_secs(30));
    exercise(stage, window);
}

pub(super) fn exercise(stage: &mut Stage, window: Window) {
    stage.focus(&window);
    stage.raise(&window);
    stage.settle(700);
    stage.key("ctrl-shift-p");
    stage.type_text("keymap::Open");
    stage.settle(250);
    stage.shot("open-keymap-command");
    stage.key("enter");
    stage.settle(500);
    stage.type_text("workspace::SplitRight");
    stage.settle(250);
    stage.shot("split-right-row");
    if let Some(frame) = stage.geometry(&window) {
        stage.click((frame.x + frame.width - 385, frame.y + 151), 1);
        stage.settle(250);
        stage.shot("recorder");
        stage.key("ctrl-shift-x");
        stage.shot("recorded");
        stage.click((frame.x + 380, frame.y + 511), 1);
        stage.wait_until("the recorded shortcut is saved", SOON, |stage| contains(stage, "ctrl-shift-x"));
        stage.wait_until("comments survive the edit", SOON, |stage| contains(stage, "Keep this note."));
        stage.key("ctrl-shift-d");
        stage.settle(300);
        stage.wait_until("the old default is disabled", SOON, |stage| stage.sessions().len() == 1);
        stage.key("ctrl-shift-x");
        stage.wait_until("the new shortcut splits", SOON, |stage| stage.sessions().len() == 2);
        stage.key("ctrl-shift-w");
        stage.settle(300);
        stage.click((frame.x + 500, frame.y + 96), 1);
        stage.key("ctrl-a");
        stage.type_text("workspace::SplitDown");
        stage.settle(250);
        stage.click((frame.x + frame.width - 385, frame.y + 151), 1);
        stage.key("ctrl-shift-x");
        stage.shot("conflict-preview");
        stage.click((frame.x + 380, frame.y + 569), 1);
        stage.wait_until("both conflicting commands remain in the file", SOON, |stage| contains(stage, "workspace::SplitRight") && contains(stage, "workspace::SplitDown"));
        stage.click((frame.x + 500, frame.y + 96), 1);
        stage.key("ctrl-a");
        stage.type_text("ctrl-shift-x");
        stage.settle(250);
        stage.shot("loaded-conflict");
        stage.click((frame.x + frame.width - 56, frame.y + 300), 1);
        stage.wait_until("resetting the losing command preserves the winner", SOON, |stage| !contains(stage, "workspace::SplitRight") && contains(stage, "workspace::SplitDown") && !contains(stage, "ctrl-shift-d"));
        stage.click((frame.x + frame.width - 56, frame.y + 160), 1);
        stage.wait_until("resetting the other command removes its null default", SOON, |stage| !contains(stage, "workspace::SplitDown") && !contains(stage, "ctrl-shift-e"));
        stage.click((frame.x + 500, frame.y + 96), 1);
        stage.key("ctrl-a");
        stage.type_text("workspace::SplitRight");
        stage.settle(250);
        stage.click((frame.x + frame.width - 385, frame.y + 151), 1);
        stage.key("ctrl-shift-t");
        stage.wait_until("recording intercepts a bound command", SOON, |stage| stage.sessions().len() == 2);
        stage.key("escape");
        stage.wait_until("Escape cancels without writing", SOON, |stage| !contains(stage, "ctrl-shift-t"));
        stage.click((frame.x + frame.width - 126, frame.y + 160), 1);
        stage.wait_until("Unbind writes a null override", SOON, |stage| contains(stage, "ctrl-shift-d") && contains(stage, "null"));
        stage.shot("unbound");
        stage.click((frame.x + frame.width - 56, frame.y + 160), 1);
        stage.wait_until("Reset removes the null override", SOON, |stage| !contains(stage, "ctrl-shift-d"));
        stage.key("ctrl-shift-d");
        stage.wait_until("the restored default splits immediately", SOON, |stage| stage.sessions().len() == 3);
        stage.key("ctrl-shift-w");
        stage.settle(300);
        stage.write_config("keymap.json", r#"{"bindings":[{"bindings":{"ctrl-shift-x":"workspace::SplitDown","alt-f12":"workspace::SplitRigth","not-a-key":"workspace::NewTerminal"}}]}"#);
        stage.settle(500);
        stage.shot("file-problems");
        stage.key("ctrl-shift-x");
        stage.wait_until("valid bindings survive neighboring errors", SOON, |stage| stage.sessions().len() == 4);
        stage.key("ctrl-shift-w");
        stage.settle(300);
        stage.click((frame.x + 500, frame.y + 96), 1);
        stage.key("ctrl-w");
        stage.settle(300);
        stage.type_line("printf 'keymap-%s\\n' closed");
        stage.wait_for_screen("Ctrl+W closes Keymap with its search focused", 1, "keymap-closed", SOON);
    }
}
