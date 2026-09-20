//! G4: mutate the reviewed diff with Source Control closed, including rename.
use super::{Scenario, PLAIN_SHELL, git_ui::git};
use crate::scenario::Stage;
use serde_json::json;
use std::{fs, process::Command, time::Duration};

pub const SCENARIO: Scenario = Scenario {
    name: "git-diff", source: "spec G4/V3", checks: "Stage and Unstage from reviewed rename diffs",
    spec: "git.md G4", plan: &["restore two diff tabs with Source Control hidden", "unstage both names of a rename", "stage both names from the working diff"],
    run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(10);
fn indexed(root: &std::path::Path, path: &str) -> bool {
    Command::new("git").current_dir(root).args(["ls-files", "--error-unmatch", "--", path])
        .output().is_ok_and(|out| out.status.success())
}
fn run(stage: &mut Stage) {
    let root = stage.out().join("repo");
    stage.expect("create repository", fs::create_dir_all(&root).is_ok());
    git(stage, &root, &["init", "-q"]);
    stage.expect("write original file", fs::write(root.join("old.txt"), "reviewed rename\n").is_ok());
    git(stage, &root, &["add", "old.txt"]);
    git(stage, &root, &["commit", "-qm", "initial"]);
    git(stage, &root, &["mv", "old.txt", "new.txt"]);
    stage.write_config("daemon.json", PLAIN_SHELL);
    stage.write_config("keymap.json", r#"{"bindings":[{"context":"Viewer","bindings":{"ctrl-alt-s":"git::Stage","ctrl-alt-u":"git::Unstage"}}]}"#);
    let saved = json!({"version":1,"windows":[{"id":1,"active":1,"tabs":[
        {"id":1,"kind":"diff","root":root,"path":"new.txt","orig_path":"old.txt","side":"staged"},
        {"id":2,"kind":"diff","root":root,"path":"new.txt","orig_path":"old.txt","side":"changes"}
    ]}],"last_active":1,"next_tab":3,"next_window":2});
    stage.expect("save diff tabs", fs::write(stage.dirs().state.join("windows.json"), saved.to_string()).is_ok());
    let app = stage.launch("diff-app", &[]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.settle(1500);
    stage.wait_until("saved first diff is active", SOON, |stage| {
        fs::read(stage.dirs().state.join("windows.json")).ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|saved| saved["windows"][0]["active"] == 1)
    });
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, SOON);
    let app = stage.launch("restored-diff-app", &[]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.settle(1200);
    stage.wait_until("relaunch keeps the first diff active", SOON, |stage| {
        fs::read(stage.dirs().state.join("windows.json")).ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|saved| saved["windows"][0]["active"] == 1)
    });
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until("staged rename diff is readable", SOON, |stage| stage.clipboard().is_some_and(|text| text.contains("reviewed rename")));
    stage.shot("staged-rename");
    if let Some(frame) = stage.geometry(&window) {
        stage.click((frame.x + frame.width - 470, frame.y + 84), 1);
    }
    stage.wait_until("diff Unstage restores old name and removes new name from index", SOON, |_| indexed(&root, "old.txt") && !indexed(&root, "new.txt"));
    stage.expect("Unstage preserves renamed working file", root.join("new.txt").exists() && !root.join("old.txt").exists());
    stage.key("ctrl-shift-w");
    stage.settle(1200);
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until("working rename diff is readable", SOON, |stage| stage.clipboard().is_some_and(|text| text.contains("reviewed rename")));
    stage.shot("working-rename");
    if let Some(frame) = stage.geometry(&window) {
        stage.click((frame.x + frame.width - 470, frame.y + 84), 1);
    }
    stage.wait_until("diff Stage applies both rename paths", SOON, |_| !indexed(&root, "old.txt") && indexed(&root, "new.txt"));
    stage.expect("Stage preserves renamed bytes", fs::read(root.join("new.txt")).is_ok_and(|bytes| bytes == b"reviewed rename\n"));
    stage.shot("staged-from-diff");
}
