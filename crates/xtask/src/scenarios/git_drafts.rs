//! Shared per-worktree commit drafts across two native windows.
use super::{PLAIN_SHELL, Scenario, git_ui::git};
use crate::scenario::Stage;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, process::Command, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "git-drafts",
    source: "spec G7/ST",
    checks: "shared drafts and edits during Commit",
    spec: "git.md G7",
    plan: &[
        "edit a shared draft from either of two windows",
        "keep a newer message when an earlier commit finishes",
    ],
    run: Some(run),
    needs_app: true,
};
const SOON: Duration = Duration::from_secs(8);
fn run(stage: &mut Stage) {
    let root = stage.out().join("repo");
    stage.expect("create repository", fs::create_dir_all(&root).is_ok());
    git(stage, &root, &["init", "-q"]);
    git(stage, &root, &["config", "user.name", "Fixture"]);
    git(
        stage,
        &root,
        &["config", "user.email", "fixture@example.invalid"],
    );
    git(stage, &root, &["config", "commit.gpgsign", "false"]);
    stage.expect(
        "write staged file",
        fs::write(root.join("file.txt"), "initial\n").is_ok(),
    );
    git(stage, &root, &["add", "file.txt"]);
    let hooks = root.join(".git/hooks");
    git(
        stage,
        &root,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    let hook = hooks.join("pre-commit");
    stage.expect("write gated hook", fs::write(&hook, "#!/bin/sh\necho entered >.git/hook-entered\nwhile [ ! -e .git/release-hook ]; do sleep 0.05; done\n").is_ok());
    stage.expect(
        "enable gated hook",
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).is_ok(),
    );
    stage.write_config("daemon.json", PLAIN_SHELL);
    stage.write_config("keymap.json", r#"{"bindings":[{"bindings":{"ctrl-alt-w":"workspace::CloseWindow"}}]}"#);
    let windows = json!({"version":1,"windows":[
        {"id":1,"git":{"pins":[root],"selected":root}},
        {"id":2,"git":{"pins":[root],"selected":root}}
    ],"last_active":1,"next_window":3,"next_tab":1});
    stage.expect(
        "seed two windows",
        fs::write(stage.dirs().state.join("windows.json"), windows.to_string()).is_ok(),
    );
    let app = stage.launch("drafts-app", &[]);
    stage.wait_until(
        "two restored windows appear",
        Duration::from_secs(30),
        |stage| stage.windows_of(app).len() == 2,
    );
    let windows = stage.windows_of(app);
    if windows.len() != 2 {
        return;
    }
    for window in &windows {
        stage.focus(window);
        stage.settle(300);
        stage.key("ctrl-shift-g");
        stage.settle(600);
    }
    let focus_field = |stage: &mut Stage, index: usize| {
        stage.raise(&windows[index]);
        stage.focus(&windows[index]);
        stage.settle(250);
        if let Some(frame) = stage.geometry(&windows[index]) {
            stage.click((frame.x + frame.width - 170, frame.y + 142), 1);
        }
    };
    focus_field(stage, 0);
    stage.type_text("Message from first window");
    focus_field(stage, 1);
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until("second window receives the first draft", SOON, |stage| {
        stage.clipboard().as_deref() == Some("Message from first window")
    });
    stage.type_text("Message from second window");
    focus_field(stage, 0);
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until("first window receives the second edit", SOON, |stage| {
        stage.clipboard().as_deref() == Some("Message from second window")
    });
    stage.key("ctrl-enter");
    stage.wait_until("Commit is waiting inside its hook", SOON, |_| {
        root.join(".git/hook-entered").exists()
    });
    focus_field(stage, 1);
    stage.key("ctrl-a");
    stage.type_text("Next commit message");
    stage.expect(
        "release hook",
        fs::write(root.join(".git/release-hook"), "go").is_ok(),
    );
    stage.wait_until("Commit uses the captured message", SOON, |_| {
        Command::new("git")
            .current_dir(&root)
            .args(["log", "-1", "--format=%s"])
            .output()
            .is_ok_and(|out| out.stdout == b"Message from second window\n")
    });
    focus_field(stage, 0);
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until("success preserves the newer shared draft", SOON, |stage| {
        stage.clipboard().as_deref() == Some("Next commit message")
    });
    stage.shot("newer-draft-preserved");
    stage.expect(
        "write next revision",
        fs::write(root.join("file.txt"), "next\n").is_ok(),
    );
    git(stage, &root, &["add", "file.txt"]);
    stage.settle(800);
    stage.key("ctrl-enter");
    stage.wait_until("next Commit succeeds", SOON, |_| {
        Command::new("git")
            .current_dir(&root)
            .args(["log", "-1", "--format=%s"])
            .output()
            .is_ok_and(|out| out.stdout == b"Next commit message\n")
    });
    stage.settle(300);
    focus_field(stage, 1);
    stage.key("ctrl-end");
    stage.type_text("Fresh after clear");
    stage.wait_until(
        "success cleared the field in the other window",
        SOON,
        |stage| {
            fs::read(stage.dirs().state.join("windows.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .is_some_and(|state| {
                    state["commit_drafts"][root.to_str().unwrap()].as_str()
                        == Some("Fresh after clear")
                })
        },
    );
    stage.shot("other-window-cleared");
    stage.expect("write third revision", fs::write(root.join("file.txt"), "third\n").is_ok());
    git(stage, &root, &["add", "file.txt"]);
    stage.expect("reset hook gate", fs::remove_file(root.join(".git/release-hook")).is_ok());
    stage.expect("reset hook signal", fs::remove_file(root.join(".git/hook-entered")).is_ok());
    stage.settle(800);
    focus_field(stage, 0);
    stage.key("ctrl-enter");
    stage.wait_until("third commit is inside the hook", SOON, |_| root.join(".git/hook-entered").exists());
    stage.key("ctrl-alt-w");
    stage.wait_until("initiating window is closed", SOON, |stage| stage.windows_of(app).len() == 1);
    stage.expect("release commit after its window closed", fs::write(root.join(".git/release-hook"), "go").is_ok());
    stage.wait_until("closed window's commit succeeds", SOON, |_| {
        Command::new("git").current_dir(&root).args(["log", "-1", "--format=%s"])
            .output().is_ok_and(|out| out.stdout == b"Fresh after clear\n")
    });
    stage.wait_until("closed window's submitted draft is cleared", SOON, |stage| {
        fs::read(stage.dirs().state.join("windows.json")).ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|state| state["commit_drafts"][root.to_str().unwrap()].is_null())
    });
    focus_field(stage, 1);
    stage.shot("commit-after-window-close");
}
