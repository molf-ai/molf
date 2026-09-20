//! Keyboard placement, tab order and geometric pane navigation (W7/W24).
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use serde_json::Value;
use std::{fs, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "keys", source: "spec W7/W24/K8", checks: "keyboard pane moves, window return, tab order and geometric focus",
    spec: "windowing.md acceptance 5–7", plan: &["move a running tab to its neighbour", "detach and return through the palette", "cycle and reorder tabs", "navigate from lower-left to the right pane"],
    run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(8);
fn state(stage: &Stage) -> Value {
    fs::read(stage.dirs().state.join("windows.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}
fn groups(node: &Value) -> Vec<Vec<u64>> {
    if node["panel_name"] == "TabPanel" {
        return vec![node["children"].as_array().into_iter().flatten().filter_map(|p| p.pointer("/info/panel/tab").and_then(Value::as_u64)).collect()];
    }
    node["children"].as_array().into_iter().flatten().flat_map(groups).collect()
}
fn input(stage: &mut Stage, ordinal: u32, marker: &str) {
    stage.type_line(&format!("echo {marker}"));
    stage.wait_until("keyboard command executes in its intended session", SOON, |stage| stage.screen(ordinal).is_some_and(|screen| screen.lines().any(|line| line.trim() == marker)));
}
fn run(stage: &mut Stage) {
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("keys-app", &["--cwd", "/tmp"]);
    let first = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&first);
    stage.wait_for_screen("shell ready", 1, "$", SOON);
    stage.type_line("keys_token=original; sleep 120");
    stage.key("ctrl-shift-d");
    stage.wait_until("split creates a second session", SOON, |stage| stage.session_infos().len() == 2);
    let before = stage.session_infos();
    stage.key("ctrl-shift-left");
    stage.key("ctrl-shift-alt-right");
    stage.wait_until("keyboard move merges the first tab into the right pane", SOON, |stage| groups(&state(stage)["windows"][0]["dock"]["center"]) == [vec![2, 1]]);
    stage.key("ctrl-c");
    stage.type_line("printf 'keys-%s\\n' \"$keys_token\"");
    stage.wait_for_screen("moved tab keeps its shell and keyboard focus", 1, "keys-original", SOON);
    stage.shot("moved-by-keyboard");
    stage.key("ctrl-shift-n");
    stage.wait_until("keyboard detach creates a second window", SOON, |stage| stage.windows_of(app).len() == 2);
    if let Some(second) = stage.windows_of(app).into_iter().find(|w| *w != first) {
        stage.focus(&second);
        stage.key("ctrl-shift-p");
        stage.type_text("workspace::DetachTab");
        stage.key("enter");
        stage.wait_until("palette return closes the detached window", SOON, |stage| stage.windows_of(app).len() == 1);
    }
    stage.focus(&first);
    input(stage, 1, "returned-by-keyboard");
    stage.key("ctrl-shift-t");
    stage.wait_until("third tab exists", SOON, |stage| stage.session_infos().len() == 3);
    stage.key("alt-3");
    input(stage, 3, "numbered-third");
    stage.key("ctrl-pagedown");
    input(stage, 2, "wrapped-to-first-tab");
    stage.key("ctrl-pageup");
    input(stage, 3, "wrapped-to-last-tab");
    stage.key("ctrl-shift-pageup");
    stage.wait_until("reorder moves the third session one slot left", SOON, |stage| groups(&state(stage)["windows"][0]["dock"]["center"]) == [vec![2, 3, 1]]);
    input(stage, 3, "reordered-still-focused");
    stage.key("ctrl-shift-pagedown");
    stage.wait_until("reorder moves the session one slot right", SOON, |stage| groups(&state(stage)["windows"][0]["dock"]["center"]) == [vec![2, 1, 3]]);
    stage.key("ctrl-shift-alt-down");
    stage.wait_until("moving without a lower neighbour creates a split", SOON, |stage| groups(&state(stage)["windows"][0]["dock"]["center"]) == [vec![2, 1], vec![3]]);
    input(stage, 3, "keyboard-edge-split");
    stage.key("ctrl-shift-alt-up");
    stage.wait_until("moving back merges the keyboard split", SOON, |stage| groups(&state(stage)["windows"][0]["dock"]["center"]) == [vec![2, 1, 3]]);
    stage.expect("write merged layout evidence", fs::write(stage.out().join("merged-layout.json"), state(stage).to_string()).is_ok());
    input(stage, 3, "keyboard-edge-merged");
    stage.key("alt-2");
    stage.key("ctrl-shift-d");
    stage.wait_until("right pane gets session four", SOON, |stage| stage.session_infos().len() == 4);
    stage.key("ctrl-shift-left");
    stage.key("ctrl-shift-e");
    stage.wait_until("lower-left pane gets session five", SOON, |stage| stage.session_infos().len() == 5);
    stage.wait_until("layout has exactly two left panes and one right pane", SOON, |stage| groups(&state(stage)["windows"][0]["dock"]["center"]) == [vec![2, 1, 3], vec![5], vec![4]]);
    input(stage, 5, "lower-left-before-navigation");
    stage.shot("three-pane-geometry");
    stage.key("ctrl-shift-right");
    input(stage, 4, "right-from-lower-left");
    stage.key("ctrl-shift-left");
    // Directional focus selects a geometrically adjacent pane, never a tool dock.
    let after = stage.session_infos();
    stage.expect("original sessions survive every placement command", before.iter().all(|old| after.iter().any(|s| s.id == old.id && s.incarnation == old.incarnation && s.lifecycle.is_running())));
    stage.shot("keyboard-layout");
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, SOON);
}
