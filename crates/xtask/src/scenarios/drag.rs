//! W10/W12: real pointer moves preserve the terminal process and ownership.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use serde_json::Value;
use std::{fs, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "drag", source: "spec W10/W12", checks: "tab moves between panes, tears off and returns without restarting",
    spec: "windowing.md acceptance 1–3", plan: &["move a running terminal to another pane", "tear it off by pointer and return it to the original window", "verify unique tabs and original shell state"],
    run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(8);
fn layout(stage: &Stage) -> Value {
    fs::read(stage.dirs().state.join("windows.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}
fn groups(node: &Value) -> Vec<Vec<u64>> {
    if node["panel_name"] == "TabPanel" {
        return vec![node["children"].as_array().into_iter().flatten().filter_map(|p| p.pointer("/info/panel/tab").and_then(Value::as_u64)).collect()];
    }
    node["children"].as_array().into_iter().flatten().flat_map(groups).collect()
}
fn run(stage: &mut Stage) {
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("drag-app", &["--cwd", "/tmp"]);
    let first = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&first);
    stage.wait_for_screen("first shell ready", 1, "$", SOON);
    stage.type_line("drag_token=original-shell; sleep 120");
    stage.key("ctrl-shift-t");
    stage.key("ctrl-shift-d");
    stage.wait_until("three running sessions in two panes", SOON, |stage| {
        stage.session_infos().len() == 3 && groups(&layout(stage)["windows"][0]["dock"]["center"]).len() == 2
    });
    let before = stage.session_infos();
    let Some(frame) = stage.geometry(&first) else { return; };
    let split = (280 + frame.width) / 2;
    stage.shot("before-drag");
    stage.drag((frame.x + 320, frame.y + 48), (frame.x + split + 120, frame.y + 48));
    stage.wait_until("first tab joins the right pane", SOON, |stage| {
        groups(&layout(stage)["windows"][0]["dock"]["center"]).iter().any(|g| g.contains(&1) && g.contains(&3))
    });
    stage.key("ctrl-c");
    stage.type_line("printf 'pane-%s\\n' \"$drag_token\"");
    stage.wait_for_screen("pane drop transfers keyboard input to the moved terminal", 1, "pane-original-shell", SOON);
    stage.type_line("sleep 120");
    stage.shot("merged-pane");
    stage.drag((frame.x + split + 120, frame.y + 48), (80, 30));
    stage.wait_until("pointer tear-off creates a second window", SOON, |stage| stage.windows_of(app).len() == 2);
    stage.shot("detached");
    if let Some(second) = stage.windows_of(app).into_iter().find(|w| *w != first) {
        stage.focus(&second);
        if let Some(detached) = stage.geometry(&second) {
            stage.drag((detached.x + 30, detached.y + 48), (frame.x + frame.width - 10, frame.y + 250));
            stage.wait_until("returning the only tab closes its detached window", SOON, |stage| stage.windows_of(app).len() == 1);
        }
    }
    stage.focus(&first);
    stage.wait_until("every original tab occurs once in the remaining window", SOON, |stage| {
        let state = layout(stage);
        let mut tabs: Vec<_> = groups(&state["windows"][0]["dock"]["center"]).into_iter().flatten().collect();
        tabs.sort_unstable();
        state["windows"].as_array().is_some_and(|w| w.len() == 1) && tabs == [1, 2, 3]
    });
    // The returned tab must own keyboard focus; its shell-local value cannot
    // survive a process replacement or be copied from another session.
    stage.key("ctrl-c");
    stage.type_line("printf 'drag-%s\\n' \"$drag_token\"");
    stage.wait_for_screen("moved terminal keeps its original shell and receives input", 1, "drag-original-shell", SOON);
    let after = stage.session_infos();
    stage.expect("all session identities and incarnations survive", before.len() == after.len() && before.iter().all(|old| after.iter().any(|s| s.id == old.id && s.incarnation == old.incarnation && s.lifecycle.is_running())));
    stage.shot("returned");
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, SOON);
}
