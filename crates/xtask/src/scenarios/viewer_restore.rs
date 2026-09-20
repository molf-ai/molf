//! W17/V10: document groups keep their saved places across relaunch.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use serde_json::{Value, json};
use std::{fs, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "viewer-restore", source: "spec W17/V10", checks: "restored document split tree and active tab",
    spec: "windowing.md W17", plan: &["restore two document groups", "read both files in their saved panes", "relaunch and retain the split tree"],
    run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(8);
fn state(stage: &Stage) -> Value {
    fs::read(stage.dirs().state.join("windows.json")).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}
fn groups(node: &Value) -> Vec<Vec<u64>> {
    if node["panel_name"] == "TabPanel" {
        return vec![node["children"].as_array().into_iter().flatten()
            .filter_map(|panel| panel["info"]["panel"]["tab"].as_u64()).collect()];
    }
    node["children"].as_array().into_iter().flatten().flat_map(groups).collect()
}
fn run(stage: &mut Stage) {
    let root = stage.out().join("files");
    stage.expect("create files", fs::create_dir_all(&root).is_ok());
    for (name, text) in [("left.txt", "left document\n"), ("right.txt", "right document\n")] {
        stage.expect("write document", fs::write(root.join(name), text).is_ok());
    }
    let group = |id| json!({"panel_name":"TabPanel","children":[{"panel_name":"Tab","children":[],"info":{"panel":{"tab":id}}}],"info":{"tabs":{"active_index":0}}});
    let saved = json!({"version":1,"windows":[{"id":1,"active":1,"tabs":[
        {"id":1,"kind":"file","root":root,"path":"left.txt"},
        {"id":2,"kind":"file","root":root,"path":"right.txt"}
    ],"dock":{"version":1,"center":{"panel_name":"StackPanel","children":[group(1),group(2)],"info":{"stack":{"axis":0,"sizes":[440.0,840.0]}}}}}],"last_active":1,"next_tab":3,"next_window":2});
    stage.expect("save two groups", fs::write(stage.dirs().state.join("windows.json"), saved.to_string()).is_ok());
    stage.write_config("daemon.json", PLAIN_SHELL);
    for pass in 0..2 {
        let app = stage.launch(&format!("restore-{pass}"), &[]);
        let window = stage.window_of(app, Duration::from_secs(30));
        stage.focus(&window);
        stage.settle(1000);
        stage.wait_until("both saved groups survive", SOON, |stage| {
            groups(&state(stage)["windows"][0]["dock"]["center"]) == vec![vec![1], vec![2]]
        });
        stage.wait_until("split direction and proportions survive", SOON, |stage| {
            let saved = state(stage);
            let split = &saved["windows"][0]["dock"]["center"]["info"]["stack"];
            let a = split["sizes"][0].as_f64().unwrap_or(0.0);
            let b = split["sizes"][1].as_f64().unwrap_or(0.0);
            split["axis"] == 0 && (a / (a + b) - 440.0 / 1280.0).abs() < 0.01
        });
        stage.key("ctrl-a"); stage.key("ctrl-c");
        stage.wait_until("saved active document receives keyboard focus", SOON, |stage| stage.clipboard().as_deref() == Some("left document\n"));
        if let Some(frame) = stage.geometry(&window) {
            stage.click((frame.x + frame.width - 150, frame.y + 210), 1);
            stage.key("ctrl-a"); stage.key("ctrl-c");
            stage.wait_until("right pane shows its own document", SOON, |stage| stage.clipboard().as_deref() == Some("right document\n"));
            stage.click((frame.x + 120, frame.y + 210), 1);
        }
        stage.shot(&format!("restored-{pass}"));
        stage.key("ctrl-shift-q");
        stage.wait_exit(app, SOON);
    }
}
