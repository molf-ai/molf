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
fn dock_panels(stage: &Stage, side: &str) -> Vec<String> {
    state(stage)["windows"][0]["dock"][side]["panel"]["children"]
        .as_array().map(|panels| panels.iter().filter_map(|p| p["panel_name"].as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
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
    let alias = stage.out().join("first-alias");
    stage.expect("create root alias", std::os::unix::fs::symlink(&first, &alias).is_ok());
    stage.write_config("daemon.json", PLAIN_SHELL);
    let initial = json!({"version":1,"windows":[{"id":1,"git":{"pins":[alias,first,second],"selected":alias}}],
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
        stage.wait_until("aliases normalize and deduplicate", SOON, |stage| {
            state(stage)["windows"][0]["git"]["pins"] == json!([first, second])
                && selected(stage, &first)
        });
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
            stage.click((frame.x + frame.width - 20, frame.y + 80), 1);
            stage.wait_until("pin button unpins current root", SOON, |stage| {
                state(stage)["windows"][0]["git"]["pins"] == json!([second])
                    && selected(stage, &second)
            });
            stage.drag((frame.x + frame.width - 210, frame.y + 48), (frame.x + 110, frame.y + 48));
            stage.settle(600);
            stage.wait_until("Git merges with Files and Projects", SOON, |stage| {
                let panels = dock_panels(stage, "left_dock");
                ["Files", "Git", "Projects"].iter().all(|name| panels.iter().any(|p| p == name))
            });
            stage.shot("git-merged-left");
            stage.drag((frame.x + 110, frame.y + 48), (frame.x + frame.width - 200, frame.y + 48));
            stage.wait_until("Git moves back to the right dock", SOON, |stage| {
                dock_panels(stage, "right_dock") == ["Git"]
            });
            stage.drag((frame.x + 110, frame.y + 48), (frame.x + frame.width - 200, frame.y + 48));
            stage.wait_until("Projects attaches to the single Git panel", SOON, |stage| {
                let panels = dock_panels(stage, "right_dock");
                panels.iter().any(|p| p == "Git") && panels.iter().any(|p| p == "Projects")
            });
            stage.shot("projects-merged-with-git");
        }
    }
}
