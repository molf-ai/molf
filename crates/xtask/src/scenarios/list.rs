//! TS8: the main Projects workflow, driven through its real dialogs and rows.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use serde_json::Value;
use std::{fs, time::Duration};
pub const SCENARIO: Scenario = Scenario {
    name: "list", source: "assembly/spike/scripts/list.sh", checks: "manual projects, hidden tabs, window ownership and CLI sessions",
    spec: "projects.md acceptance 1–3, 6", plan: &["create and choose a project through dialogs", "rename and hide a running shell, then reopen it", "inherit home and cwd, detach a row, and spawn a hidden CLI session", "restore both windows without replacing the shells"],
    run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(8);
fn projects(stage: &Stage) -> Value {
    fs::read(stage.dirs().state.join("daemon/state.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).map(|s| s["projects"].clone()).unwrap_or(Value::Null)
}
fn focus_projects(stage: &mut Stage) {
    stage.key("ctrl-shift-p"); stage.type_text("workspace::FocusProjects"); stage.key("enter");
}
fn run(stage: &mut Stage) {
    let root = stage.out().join("List Project");
    stage.expect("create fixture folder", fs::create_dir_all(&root).is_ok());
    super::git_ui::git(stage, &root, &["init", "-q"]);
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("list-app", &["--cwd", root.to_str().unwrap()]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.wait_for_screen("initial shell ready", 1, "$", SOON);
    let before = stage.session_infos();
    stage.expect("startup does not invent a project", before.len() == 1 && before[0].home.is_none() && projects(stage).as_array().is_none_or(|p| p.is_empty()));
    stage.type_line("list_token=original");
    stage.shot("free-shell");
    stage.key("ctrl-shift-o");
    stage.settle(500);
    stage.key("ctrl-a"); stage.key("ctrl-c");
    stage.wait_until("new project defaults to the source root", SOON, |stage| stage.clipboard().as_deref() == root.to_str());
    stage.shot("new-project");
    stage.key("enter");
    stage.wait_until("dialog creates exactly one project without filing the shell", SOON, |stage| projects(stage).as_array().is_some_and(|p| p.len() == 1) && stage.session_infos().first().is_some_and(|s| s.home.is_none()));
    stage.key("ctrl-shift-m"); stage.type_text("List Project"); stage.key("enter");
    stage.wait_until("picker explicitly assigns home", SOON, |stage| stage.session_infos().first().is_some_and(|s| s.home.as_ref().is_some_and(|p| p.as_path() == root)));
    stage.type_line("cd /tmp");
    stage.wait_until("cd preserves the manual home and creates no project", SOON, |stage| projects(stage).as_array().is_some_and(|p| p.len() == 1) && stage.session_infos().first().is_some_and(|s| s.cwd.as_path() == std::path::Path::new("/tmp") && s.home.as_ref().is_some_and(|p| p.as_path() == root)));
    focus_projects(stage);
    stage.key("f2"); stage.type_text("List shell"); stage.key("enter");
    stage.wait_until("rename reaches the daemon", SOON, |stage| stage.session_infos().first().is_some_and(|s| s.name == "List shell"));
    let listed = stage.cli(&["list"]);
    stage.expect("CLI sees the renamed session", listed.code == Some(0) && listed.stdout.contains("List shell"));
    stage.key("escape");
    stage.type_line("sleep 120");
    stage.key("ctrl-shift-w");
    stage.wait_until("hidden tab leaves the session and last window alive", SOON, |stage| super::ownership::consistent(stage, 1, &[]) && stage.session_infos().first().is_some_and(|s| s.id == before[0].id && s.incarnation == before[0].incarnation && s.lifecycle.is_running()));
    stage.shot("hidden-shell");
    stage.key("enter");
    stage.wait_until("Enter reopens the hidden row", SOON, |stage| super::ownership::consistent(stage, 1, &[1]));
    stage.key("ctrl-c");
    stage.type_line("printf 'reopened-%s\\n' \"$list_token\"");
    stage.wait_for_screen("reopening retains the original shell and input", 1, "reopened-original", SOON);
    stage.key("ctrl-shift-t");
    stage.wait_until("new shell inherits the manual home and live cwd", SOON, |stage| {
        let sessions = stage.session_infos();
        sessions.len() == 2 && sessions.iter().all(|s| s.cwd.as_path() == std::path::Path::new("/tmp") && s.home.as_ref().is_some_and(|p| p.as_path() == root))
    });
    let Some(frame) = stage.geometry(&window) else { return; };
    stage.drag((frame.x + 110, frame.y + 167), (80, 30));
    stage.wait_until("row tear-off preserves unique tabs in two windows", SOON, |stage| stage.windows_of(app).len() == 2 && super::ownership::consistent(stage, 2, &[1, 2]));
    stage.focus(&window);
    stage.raise(&window);
    stage.settle(400);
    stage.shot("foreign-row");
    let spawned = stage.cli(&["spawn", "--cwd", "/tmp"]);
    stage.expect("CLI spawn succeeds", spawned.code == Some(0));
    stage.wait_until("CLI session stays free and hidden", SOON, |stage| stage.session_infos().iter().any(|s| s.ordinal == 3 && s.home.is_none()) && super::ownership::consistent(stage, 2, &[1, 2]));
    stage.settle(300);
    stage.shot("cli-hidden");
    let sessions = stage.session_infos();
    stage.key("ctrl-shift-q"); stage.wait_exit(app, SOON);
    let restored = stage.launch("list-restored", &[]);
    stage.wait_until("plain launch restores both windows and keeps CLI session hidden", Duration::from_secs(30), |stage| stage.windows_of(restored).len() == 2 && super::ownership::consistent(stage, 2, &[1, 2]));
    let after = stage.session_infos();
    stage.expect("restoration preserves every process and manual home", after.len() == sessions.len() && sessions.iter().all(|old| after.iter().any(|s| s.id == old.id && s.incarnation == old.incarnation && s.home == old.home && s.cwd == old.cwd && s.lifecycle.is_running())));
    let restored_window = stage.window_of(restored, SOON);
    stage.focus(&restored_window);
    stage.raise(&restored_window);
    stage.settle(400);
    stage.shot("restored-windows");
    let opened = stage.cli(&[root.to_str().unwrap()]);
    stage.expect("explicit directory launch succeeds", opened.code == Some(0));
    stage.wait_until("explicit directory adds one window and one session", SOON, |stage| {
        stage.windows_of(restored).len() == 3 && stage.session_infos().len() == 4
            && super::ownership::consistent(stage, 3, &[1, 2, 3])
    });
    let final_sessions = stage.session_infos();
    stage.expect("directory launch preserves existing shells and uses the requested cwd", sessions.iter().all(|old| final_sessions.iter().any(|s| s.id == old.id && s.incarnation == old.incarnation && s.lifecycle.is_running())) && final_sessions.iter().any(|s| s.ordinal == 4 && s.cwd.as_path() == root));
    stage.key("ctrl-shift-q"); stage.wait_exit(restored, SOON);
}
