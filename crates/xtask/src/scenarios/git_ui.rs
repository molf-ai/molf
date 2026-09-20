//! G3/G7/G8: real repository snapshots and viewer data, without an agent.
use super::{PLAIN_SHELL, Scenario};
use crate::scenario::Stage;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "git-ui",
    source: "spec G3/G7/G8",
    checks: "Staged/Changes, live diffs, Stage/Unstage, commit drafts and hooks",
    spec: "git.md",
    plan: &[
        "show staged and unstaged versions of the same file",
        "open both diffs and the working file with the keyboard",
        "hide the panel and update the open diff without full status",
        "stage and unstage one file without touching its neighbor",
        "preserve a draft after a refused hook, then commit with Ctrl+Enter",
    ],
    run: Some(run),
    needs_app: true,
};
const SOON: Duration = Duration::from_secs(8);
pub(super) fn git(stage: &mut Stage, root: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .is_ok_and(|out| out.status.success());
    stage.expect(&format!("fixture git {}", args.join(" ")), ok);
}
fn copy(stage: &mut Stage) {
    stage.key("ctrl-a");
    stage.key("ctrl-c");
}
fn run(stage: &mut Stage) {
    stage.set_env("RUST_BACKTRACE", "1");
    let fixture = stage.out().join("fixture");
    stage.expect(
        "create repository folder",
        fs::create_dir_all(&fixture).is_ok(),
    );
    git(stage, &fixture, &["init", "-q"]);
    let path = fixture.join("main.txt");
    stage.expect("write base", fs::write(&path, "base-version\n").is_ok());
    git(stage, &fixture, &["add", "--", "main.txt"]);
    git(stage, &fixture, &["commit", "-qm", "base"]);
    stage.expect(
        "write staged version",
        fs::write(&path, "staged-version\n").is_ok(),
    );
    git(stage, &fixture, &["add", "--", "main.txt"]);
    stage.expect(
        "write working version",
        fs::write(&path, "working-one\n").is_ok(),
    );
    stage.expect(
        "write untracked",
        fs::write(fixture.join("z-new.txt"), "untracked-text\n").is_ok(),
    );
    let bin = stage.out().join("bin");
    let calls = stage.out().join("status-calls");
    let real_git = crate::procs::on_path("git").unwrap();
    let quote = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
    stage.expect(
        "create Git observer wrapper",
        fs::create_dir_all(&bin).is_ok(),
    );
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *\" status \"*) printf 'status\\n' >> {} ;; esac\nexec {} \"$@\"\n",
        quote(&calls),
        quote(&real_git)
    );
    stage.expect(
        "write Git observer wrapper",
        fs::write(bin.join("git"), script).is_ok(),
    );
    stage.expect(
        "make Git wrapper executable",
        fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).is_ok(),
    );
    stage.prepend_path(&bin);
    stage.write_config("daemon.json", PLAIN_SHELL);
    stage.write_config("keymap.json", r#"{"bindings":[{"context":"GitPanel","bindings":{"ctrl-alt-s":"git::Stage","ctrl-alt-u":"git::Unstage"}}]}"#);
    let app = stage.launch("git-app", &["--cwd", fixture.to_str().unwrap()]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.settle(700);
    stage.key("ctrl-shift-g");
    stage.settle(1000);
    if let Some(frame) = stage.geometry(&window) {
        let pin = (frame.x + frame.width - 20, frame.y + 80);
        for pinned in [true, false] {
            stage.click(pin, 1);
            stage.wait_until(if pinned { "pin current automatic repository" } else { "unpin retains automatic repository" }, SOON, |stage| {
                let saved: serde_json::Value = fs::read(stage.dirs().state.join("windows.json"))
                    .ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
                let git = &saved["windows"][0]["git"];
                git["selected"].as_str() == fixture.to_str()
                    && git["pins"].as_array().is_some_and(|pins| pins.len() == usize::from(pinned))
            });
        }
    }
    stage.shot("status");
    stage.key("down");
    stage.key("enter");
    stage.settle(700);
    copy(stage);
    stage.wait_until("Staged diff compares HEAD and index", SOON, |stage| {
        stage.clipboard().is_some_and(|s| {
            s.contains("- base-version")
                && s.contains("+ staged-version")
                && !s.contains("working-one")
        })
    });
    stage.shot("staged");
    stage.key("ctrl-shift-w");
    stage.settle(300);
    stage.key("ctrl-shift-g");
    stage.key("ctrl-shift-g");
    stage.settle(700);
    stage.key("down");
    stage.key("down");
    stage.key("enter");
    stage.settle(700);
    copy(stage);
    stage.wait_until(
        "Changes diff compares index and working file",
        SOON,
        |stage| {
            stage.clipboard().is_some_and(|s| {
                s.contains("- staged-version")
                    && s.contains("+ working-one")
                    && !s.contains("base-version")
            })
        },
    );
    stage.shot("changes");
    stage.key("ctrl-shift-g");
    stage.settle(900);
    stage.expect(
        "visible panel ran status",
        fs::read_to_string(&calls).is_ok_and(|s| s.contains("status")),
    );
    stage.expect("clear status probe", fs::write(&calls, "").is_ok());
    stage.expect(
        "external edit with the same porcelain status",
        fs::write(&path, "working-two\n").is_ok(),
    );
    stage.settle(900);
    copy(stage);
    stage.wait_until(
        "hidden panel does not stop open diff reload",
        SOON,
        |stage| {
            stage
                .clipboard()
                .is_some_and(|s| s.contains("+ working-two") && !s.contains("working-one"))
        },
    );
    stage.shot("hidden-updated");
    stage.expect(
        "hidden panel and live diff do not run full status",
        fs::read_to_string(&calls).is_ok_and(|s| s.is_empty()),
    );
    stage.key("ctrl-shift-w");
    stage.settle(300);
    stage.key("ctrl-shift-g");
    stage.settle(700);
    stage.key("down");
    stage.key("alt-enter");
    stage.settle(700);
    copy(stage);
    stage.wait_until("Open file reads the working copy", SOON, |stage| {
        stage.clipboard().as_deref() == Some("working-two\n")
    });
    stage.key("ctrl-shift-w");
    stage.settle(300);
    stage.type_line("printf 'git-ui-%s\\n' closed");
    stage.wait_for_screen(
        "viewer close returns input to shell",
        1,
        "git-ui-closed",
        SOON,
    );
    stage.key("ctrl-shift-g");
    stage.key("ctrl-shift-g");
    stage.settle(700);
    for _ in 0..3 {
        stage.key("up");
    }
    stage.key("down");
    stage.key("ctrl-alt-s");
    stage.wait_until("Stage captures the selected working file", SOON, |_| {
        Command::new(&real_git)
            .current_dir(&fixture)
            .args(["show", ":main.txt"])
            .output()
            .is_ok_and(|out| out.status.success() && out.stdout == b"working-two\n")
    });
    stage.settle(700);
    stage.shot("staged-action");
    stage.expect(
        "Stage leaves the unselected file untracked",
        !Command::new(&real_git)
            .current_dir(&fixture)
            .args(["ls-files", "--error-unmatch", "z-new.txt"])
            .output()
            .unwrap()
            .status
            .success(),
    );
    for _ in 0..3 {
        stage.key("up");
    }
    stage.key("ctrl-alt-u");
    stage.wait_until(
        "Unstage restores HEAD without touching the working file",
        SOON,
        |_| {
            Command::new(&real_git)
                .current_dir(&fixture)
                .args(["show", ":main.txt"])
                .output()
                .is_ok_and(|out| out.status.success() && out.stdout == b"base-version\n")
                && fs::read(&path).is_ok_and(|bytes| bytes == b"working-two\n")
        },
    );
    stage.settle(500);
    stage.shot("unstaged-action");
    stage.key("down");
    stage.key("ctrl-alt-s");
    stage.wait_until("prepare staged file for Commit", SOON, |_| {
        Command::new(&real_git)
            .current_dir(&fixture)
            .args(["show", ":main.txt"])
            .output()
            .is_ok_and(|out| out.stdout == b"working-two\n")
    });
    git(stage, &fixture, &["config", "user.name", "Fixture"]);
    git(
        stage,
        &fixture,
        &["config", "user.email", "fixture@example.invalid"],
    );
    git(stage, &fixture, &["config", "commit.gpgsign", "false"]);
    let hook_dir = fixture.join(".git/hooks");
    git(
        stage,
        &fixture,
        &["config", "core.hooksPath", hook_dir.to_str().unwrap()],
    );
    let hook = hook_dir.join("pre-commit");
    stage.expect("install refusing hook", fs::write(&hook, "#!/bin/sh\necho ran >.git/ui-hook-ran\necho 'Fixture hook rejected commit' >&2\nexit 1\n").is_ok());
    stage.expect(
        "enable refusing hook",
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).is_ok(),
    );
    stage.settle(700);
    if let Some(frame) = stage.geometry(&window) {
        stage.click((frame.x + frame.width - 160, frame.y + 142), 1);
        stage.type_text("Commit from Source Control");
        stage.wait_until("commit draft is persisted", SOON, |stage| {
            !stage
                .files_mentioning("Commit from Source Control")
                .is_empty()
        });
        stage.shot("commit-ready");
        stage.key("ctrl-enter");
        stage.wait_until("Commit runs the configured hook", SOON, |_| {
            fixture.join(".git/ui-hook-ran").exists()
        });
        stage.settle(500);
        stage.key("ctrl-a");
        stage.key("ctrl-c");
        stage.wait_until("a rejected hook preserves the message", SOON, |stage| {
            stage.clipboard().as_deref() == Some("Commit from Source Control")
        });
        stage.shot("commit-refused");
        stage.expect("remove refusing hook", fs::remove_file(&hook).is_ok());
        stage.key("ctrl-enter");
        stage.wait_until("Ctrl+Enter commits the staged index", SOON, |_| {
            Command::new(&real_git)
                .current_dir(&fixture)
                .args(["log", "-1", "--format=%s"])
                .output()
                .is_ok_and(|out| out.stdout == b"Commit from Source Control\n")
        });
        stage.wait_until("success clears the submitted draft", SOON, |stage| {
            stage
                .files_mentioning("Commit from Source Control")
                .is_empty()
        });
        stage.expect(
            "Commit does not stage the untracked neighbor",
            !Command::new(&real_git)
                .current_dir(&fixture)
                .args(["show", "HEAD:z-new.txt"])
                .output()
                .unwrap()
                .status
                .success(),
        );
        stage.shot("committed");
        stage.expect("edit tracked file for batch staging", fs::write(&path, "batch-version\n").is_ok());
        stage.settle(900);
        // Focus the empty part of the list without opening a diff.
        stage.click((frame.x + frame.width - 160, frame.y + frame.height - 100), 1);
        stage.settle(300);
        stage.key("down");
        stage.key("shift-down");
        stage.shot("batch-selection");
        stage.key("ctrl-alt-s");
        stage.wait_until("Stage captures both explicitly selected files", SOON, |_| {
            Command::new(&real_git).current_dir(&fixture).args(["diff", "--cached", "--name-only"])
                .output().is_ok_and(|out| out.stdout == b"main.txt\nz-new.txt\n")
        });
        stage.settle(600);
        stage.key("down");
        stage.key("ctrl-down");
        stage.key("space");
        stage.key("ctrl-alt-u");
        stage.wait_until("Unstage handles the selected list without changing files", SOON, |_| {
            Command::new(&real_git).current_dir(&fixture).args(["diff", "--cached", "--name-only"])
                .output().is_ok_and(|out| out.status.success() && out.stdout.is_empty())
                && fs::read(&path).is_ok_and(|bytes| bytes == b"batch-version\n")
                && fixture.join("z-new.txt").exists()
        });
        stage.shot("batch-unstaged");
    }
}
