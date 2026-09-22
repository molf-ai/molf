//! W17/V10: document groups keep their saved places across relaunch.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use serde_json::{Value, json};
use std::{fs, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "viewer-restore", source: "spec W17/V10", checks: "document splits, live-save viewport and crash recovery",
    spec: "windowing.md W17", plan: &["restore two document groups", "scroll and atomically append to the right file", "kill the GUI and restore the reading line, focus and split tree", "repeat restoration after a normal quit"],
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
    let mut right = (0..500).map(|line| format!("Line {line}: retained-view-marker\n")).collect::<String>();
    for (name, text) in [("left.txt", "left document\n"), ("right.txt", right.as_str())] {
        stage.expect("write document", fs::write(root.join(name), text).is_ok());
    }
    let group = |id| json!({"panel_name":"TabPanel","children":[{"panel_name":"Tab","children":[],"info":{"panel":{"tab":id}}}],"info":{"tabs":{"active_index":0}}});
    let saved = json!({"version":1,"windows":[{"id":1,"active":1,"tabs":[
        {"id":1,"kind":"file","root":root,"path":"left.txt"},
        {"id":2,"kind":"file","root":root,"path":"right.txt"}
    ],"dock":{"version":1,"center":{"panel_name":"StackPanel","children":[group(1),group(2)],"info":{"stack":{"axis":0,"sizes":[440.0,840.0]}}}}}],"last_active":1,"next_tab":3,"next_window":2});
    stage.expect("save two groups", fs::write(stage.dirs().state.join("windows.json"), saved.to_string()).is_ok());
    stage.write_config("daemon.json", PLAIN_SHELL);
    let mut saved_line = 0;
    for pass in 0..3 {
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
        if pass > 0 {
            stage.wait_until("right viewport returns to its saved line before interaction", SOON, |stage| top_line(stage) == saved_line);
        }
        stage.key("ctrl-a"); stage.key("ctrl-c");
        stage.wait_until("saved active document receives keyboard focus", SOON, |stage| stage.clipboard().as_deref() == Some("left document\n"));
        if let Some(frame) = stage.geometry(&window) {
            stage.click((frame.x + frame.width - 150, frame.y + 210), 1);
            stage.key("ctrl-a"); stage.key("ctrl-c");
            stage.wait_until("right pane shows its own document", SOON, |stage| stage.clipboard().as_deref() == Some(right.as_str()));
            if pass == 0 {
                stage.wheel((frame.x + frame.width - 150, frame.y + 400), 12);
                stage.wait_until("right document scrolls away from the beginning", SOON, |stage| top_line(stage) > 10);
                stage.settle(400);
                let before_save = top_line(stage);
                stage.note(&format!("viewport before atomic save: line {before_save}"));
                stage.shot("before-atomic-save");
                right.push_str("Atomic replacement arrived.\n");
                stage.expect("write an atomic replacement", fs::write(root.join("replacement.tmp"), &right).is_ok());
                stage.expect("replace the open file", fs::rename(root.join("replacement.tmp"), root.join("right.txt")).is_ok());
                stage.settle(900);
                stage.note(&format!("viewport after atomic save: line {}", top_line(stage)));
                stage.expect("appending by atomic save retains the viewport", top_line(stage) == before_save);
                stage.shot("atomic-save-viewport");
                stage.key("ctrl-a"); stage.key("ctrl-c");
                stage.wait_until("the same viewer receives the complete replacement", SOON, |stage| stage.clipboard().as_deref() == Some(right.as_str()));
                stage.expect("confirmed replacement preserves the reading line", top_line(stage) == before_save);
                right = format!("{}{right}", "Inserted above the viewport.\n".repeat(12));
                stage.expect("prepend lines above the viewport", fs::write(root.join("replacement.tmp"), &right).is_ok()
                    && fs::rename(root.join("replacement.tmp"), root.join("right.txt")).is_ok());
                stage.wait_until("prepending keeps the same content at the top", SOON, |stage| top_line(stage) == before_save + 12);
                stage.shot("prepended-content-anchor");
                stage.key("ctrl-a"); stage.key("ctrl-c");
                stage.wait_until("prepended content reaches the open viewer", SOON, |stage| stage.clipboard().as_deref() == Some(right.as_str()));
                right = right.lines().skip(12).map(|line| format!("{line}\n")).collect();
                stage.expect("remove the lines above the viewport", fs::write(root.join("replacement.tmp"), &right).is_ok()
                    && fs::rename(root.join("replacement.tmp"), root.join("right.txt")).is_ok());
                stage.wait_until("removal keeps the same content at the top", SOON, |stage| top_line(stage) == before_save);
                stage.shot("removed-content-anchor");
                stage.wheel((frame.x + frame.width - 150, frame.y + 400), 3);
                stage.settle(400);
            }
            stage.click((frame.x + 120, frame.y + 210), 1);
        }
        stage.shot(&format!("restored-{pass}"));
        stage.wait_until("left document is the persisted active tab", SOON, |stage| state(stage)["windows"][0]["active"] == 1);
        saved_line = top_line(stage);
        stage.expect("file content is not written into application state", stage.files_mentioning("retained-view-marker").is_empty());
        if pass == 0 { stage.kill9(app); } else { stage.key("ctrl-shift-q"); stage.wait_exit(app, SOON); }
    }
}

fn top_line(stage: &Stage) -> u64 {
    state(stage)["windows"][0]["tabs"].as_array().and_then(|tabs| tabs.iter().find(|tab| tab["id"] == 2))
        .and_then(|tab| tab["top_line"].as_u64()).unwrap_or(0)
}
