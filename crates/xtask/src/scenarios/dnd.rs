//! Tool docking and edge splits through real pointer gestures.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use serde_json::Value;
use std::{fs, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "dnd", source: "spec W5/W17", checks: "tool docking, edge split, merge, focus and persistence",
    spec: "windowing.md docks and drop zones", plan: &["move Projects to the right dock", "drop a terminal on the bottom edge", "merge the panes and preserve sessions and settings comments"],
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
fn vertical_split(node: &Value) -> bool {
    if node["info"]["stack"]["axis"] == 1 && groups(node) == [vec![1], vec![2]] { return true; }
    node["children"].as_array().is_some_and(|children| children.iter().any(vertical_split))
}
fn run(stage: &mut Stage) {
    stage.write_config("daemon.json", PLAIN_SHELL);
    let settings = "// Keep this user comment.\n{}\n";
    stage.write_config("settings.json", settings);
    let app = stage.launch("dnd-app", &["--cwd", "/tmp"]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.wait_for_screen("first shell ready", 1, "$", SOON);
    stage.type_line("dnd_token=first-shell");
    stage.key("ctrl-shift-g");
    stage.settle(400);
    let Some(frame) = stage.geometry(&window) else { return; };
    stage.drag((frame.x + frame.width - 210, frame.y + 48), (frame.x + 160, frame.y + 48));
    stage.wait_until("Git merges with Projects in the left dock", SOON, |stage| {
        state(stage)["windows"][0]["dock"]["left_dock"]["panel"]["children"].as_array().is_some_and(|p| {
            p.iter().any(|p| p["panel_name"] == "Git") && p.iter().any(|p| p["panel_name"] == "Projects")
        })
    });
    stage.shot("git-with-projects");
    stage.drag((frame.x + 150, frame.y + 48), (frame.x + frame.width - 10, frame.y + 250));
    stage.wait_until("Git moves back to the right edge", SOON, |stage| {
        state(stage)["windows"][0]["dock"]["right_dock"]["panel"]["children"].as_array().is_some_and(|p| p.iter().any(|p| p["panel_name"] == "Git"))
    });
    stage.drag((frame.x + 110, frame.y + 48), (frame.x + frame.width - 210, frame.y + 48));
    stage.wait_until("Projects is persisted in the right dock", SOON, |stage| {
        state(stage)["windows"][0]["dock"]["right_dock"]["panel"]["children"].as_array().is_some_and(|p| p.iter().any(|p| p["panel_name"] == "Projects"))
    });
    stage.shot("projects-right");
    // Explicitly activate the terminal before testing the source of NewTerminal.
    stage.click((frame.x + 400, frame.y + 200), 1);
    stage.key("ctrl-shift-t");
    stage.wait_until("second terminal exists", SOON, |stage| stage.session_infos().len() == 2);
    stage.type_line("dnd_token=second-shell");
    stage.key("alt-1");
    stage.wait_until("first tab activation is persisted before the cancellation snapshot", SOON, |stage| state(stage)["windows"][0]["active"] == 1);
    let before = stage.session_infos();
    let before_cancel = state(stage)["windows"][0]["dock"]["center"].clone();
    stage.drag_begin((frame.x + 390, frame.y + 48));
    stage.drag_to((frame.x + 600, frame.y + frame.height - 35));
    stage.key("escape");
    stage.drag_end();
    stage.settle(400);
    let cancelled_layout = state(stage)["windows"][0]["dock"]["center"] == before_cancel;
    stage.expect("Escape cancels the edge drop without changing layout", cancelled_layout);
    stage.type_line("printf 'cancel-%s\\n' \"$dnd_token\"");
    stage.wait_for_screen("cancelled drag preserves the original keyboard destination", 1, "cancel-first-shell", SOON);
    stage.shot("cancelled-drag");
    stage.drag_begin((frame.x + 390, frame.y + 48));
    stage.drag_to((80, 30));
    stage.key("escape");
    stage.drag_end();
    stage.settle(400);
    let no_tearoff = stage.windows_of(app).len() == 1 && state(stage)["windows"][0]["dock"]["center"] == before_cancel;
    stage.expect("Escape outside the window prevents tear-off", no_tearoff);
    stage.drag_begin((frame.x + 390, frame.y + 48));
    stage.drag_to((frame.x + 600, frame.y + frame.height - 35));
    stage.shot("bottom-drop-hover");
    stage.drag_end();
    stage.wait_until("bottom drop creates two terminal panes", SOON, |stage| vertical_split(&state(stage)["windows"][0]["dock"]["center"]));
    stage.type_line("printf 'edge-%s\\n' \"$dnd_token\"");
    stage.wait_for_screen("edge drop focuses the moved terminal", 2, "edge-second-shell", SOON);
    stage.shot("split-down");
    stage.drag((frame.x + 320, frame.y + 48), (frame.x + 420, frame.y + frame.height / 2 + 20));
    stage.wait_until("dropping into the lower strip merges both panes", SOON, |stage| {
        let groups = groups(&state(stage)["windows"][0]["dock"]["center"]);
        groups.len() == 1 && groups[0].len() == 2 && groups[0].contains(&1) && groups[0].contains(&2)
    });
    stage.type_line("printf 'merge-%s\\n' \"$dnd_token\"");
    stage.wait_for_screen("merged first terminal receives input", 1, "merge-first-shell", SOON);
    let after = stage.session_infos();
    stage.expect("docking preserves session identities", before.len() == after.len() && before.iter().all(|old| after.iter().any(|s| s.id == old.id && s.incarnation == old.incarnation && s.lifecycle.is_running())));
    stage.expect("layout edits leave settings comments intact", fs::read_to_string(stage.dirs().config.join("settings.json")).is_ok_and(|text| text == settings));
    stage.shot("merged");
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, SOON);
    let restored = stage.launch("dnd-restored", &[]);
    let window = stage.window_of(restored, Duration::from_secs(30));
    stage.focus(&window);
    stage.wait_until("restored layout keeps Projects on the right and both terminal tabs", SOON, |stage| {
        let state = state(stage);
        let groups = groups(&state["windows"][0]["dock"]["center"]);
        groups.len() == 1 && groups[0].len() == 2
            && state["windows"][0]["dock"]["right_dock"]["panel"]["children"].as_array().is_some_and(|p| p.iter().any(|p| p["panel_name"] == "Projects"))
    });
    stage.type_line("printf 'restored-%s\\n' \"$dnd_token\"");
    stage.wait_for_screen("restored active tab still owns the original shell", 1, "restored-first-shell", SOON);
    stage.shot("restored-layout");
    stage.key("ctrl-shift-q");
    stage.wait_exit(restored, SOON);
}
