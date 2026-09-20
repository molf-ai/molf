//! G7: repository choice and commit drafts survive context switches.
use super::{PLAIN_SHELL, Scenario, git_ui::git};
use crate::scenario::Stage;
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};

pub const SCENARIO: Scenario = Scenario {
    name: "git-roots",
    source: "spec G7/ST",
    checks: "repository switcher and independent drafts",
    spec: "git.md G7",
    plan: &[
        "restore two pinned roots with distinct commit drafts",
        "switch repositories without carrying the previous message into the new root",
        "save an edit and return to the other root without losing either draft",
    ],
    run: Some(run),
    needs_app: true,
};
const SOON: Duration = Duration::from_secs(8);
fn state(stage: &Stage) -> Value {
    fs::read(stage.dirs().state.join("windows.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null)
}
fn selected(stage: &Stage, root: &Path) -> bool {
    state(stage)["windows"].as_array().is_some_and(|windows| {
        windows
            .iter()
            .any(|window| window["git"]["selected"].as_str() == root.to_str())
    })
}
fn draft(stage: &Stage, root: &Path) -> Option<String> {
    state(stage)["commit_drafts"][root.to_str().unwrap()]
        .as_str()
        .map(str::to_owned)
}
fn run(stage: &mut Stage) {
    let first = stage.out().join("first");
    let second = stage.out().join("second");
    for root in [&first, &second] {
        stage.expect("create repository", fs::create_dir_all(root).is_ok());
        git(stage, root, &["init", "-q"]);
        stage.expect(
            "write fixture",
            fs::write(root.join("file.txt"), b"staged\n").is_ok(),
        );
        git(stage, root, &["add", "file.txt"]);
    }
    stage.write_config("daemon.json", PLAIN_SHELL);
    let initial = json!({"version":1,"windows":[{"id":1,"git":{"pins":[first,second],"selected":first}}],
        "last_active":1,"next_window":2,"next_tab":1,
        "commit_drafts":{first.to_str().unwrap():"First repository draft",second.to_str().unwrap():"Second repository draft"}});
    stage.expect(
        "seed saved roots and drafts",
        fs::write(stage.dirs().state.join("windows.json"), initial.to_string()).is_ok(),
    );
    let app = stage.launch("roots-app", &[]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.settle(700);
    stage.key("ctrl-shift-g");
    stage.settle(800);
    if let Some(frame) = stage.geometry(&window) {
        let picker = (frame.x + frame.width - 265, frame.y + 80);
        let field = (frame.x + frame.width - 170, frame.y + 142);
        stage.click(field, 1);
        stage.key("ctrl-a");
        stage.key("ctrl-c");
        stage.wait_until("first root restores its draft", SOON, |stage| {
            stage.clipboard().as_deref() == Some("First repository draft")
        });
        stage.click(picker, 1);
        stage.shot("repository-menu");
        stage.key("down");
        stage.key("down");
        stage.key("enter");
        stage.wait_until("switcher selects the second root", SOON, |stage| {
            selected(stage, &second)
        });
        stage.settle(400);
        stage.click(field, 1);
        stage.key("ctrl-a");
        stage.key("ctrl-c");
        stage.wait_until("second root has its own message", SOON, |stage| {
            stage.clipboard().as_deref() == Some("Second repository draft")
        });
        stage.type_text("Edited second draft");
        stage.wait_until("second edit is saved to the second root", SOON, |stage| {
            draft(stage, &second).as_deref() == Some("Edited second draft")
        });
        stage.click(picker, 1);
        stage.key("down");
        stage.key("enter");
        stage.wait_until("switcher returns to first root", SOON, |stage| {
            selected(stage, &first)
        });
        stage.settle(400);
        stage.click(field, 1);
        stage.key("ctrl-a");
        stage.key("ctrl-c");
        stage.wait_until(
            "switching did not overwrite the first draft",
            SOON,
            |stage| stage.clipboard().as_deref() == Some("First repository draft"),
        );
        stage.expect(
            "the edited second draft is retained",
            draft(stage, &second).as_deref() == Some("Edited second draft"),
        );
        stage.shot("returned-to-first");
        stage.key("ctrl-shift-q");
        stage.wait_exit(app, SOON);
        let restored = stage.launch("restored-roots", &[]);
        let restored_window = stage.window_of(restored, Duration::from_secs(30));
        stage.focus(&restored_window);
        stage.settle(800);
        if let Some(frame) = stage.geometry(&restored_window) {
            stage.click((frame.x + frame.width - 170, frame.y + 142), 1);
            stage.key("ctrl-a");
            stage.key("ctrl-c");
            stage.wait_until(
                "relaunch restores the selected root's draft",
                SOON,
                |stage| stage.clipboard().as_deref() == Some("First repository draft"),
            );
            stage.expect(
                "relaunch retains the other draft",
                draft(stage, &second).as_deref() == Some("Edited second draft"),
            );
            stage.shot("restored-drafts");
        }
    }
}
