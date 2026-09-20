//! P18/P30: project creation and explicit filing through keyboard dialogs.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use std::{fs, time::Duration};
use serde_json::Value;

pub const SCENARIO: Scenario = Scenario {
    name: "project-picker", source: "spec P18/P30", checks: "create, search, move and unfile with the keyboard",
    spec: "projects.md P18/P30", plan: &["create a project without filing the current session", "search and choose its home", "cd preserves home; No project unfiles the session"],
    run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(8);
fn run(stage: &mut Stage) {
    let root = stage.out().join("Picker Project");
    stage.expect("create fixture folder", fs::create_dir_all(&root).is_ok());
    super::git_ui::git(stage, &root, &["init", "-q"]);
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("project-picker-app", &["--cwd", root.to_str().unwrap()]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.wait_for_screen("shell ready", 1, "$", SOON);
    stage.key("ctrl-shift-o");
    stage.settle(600);
    stage.key("ctrl-a");
    stage.key("ctrl-c");
    stage.wait_until("project path has keyboard focus and the current root", SOON, |stage| stage.clipboard().as_deref() == root.to_str());
    stage.shot("new-project");
    stage.key("enter");
    stage.wait_until("dialog creates the project", SOON, |stage| {
        fs::read(stage.dirs().state.join("daemon/state.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|state| state["projects"].as_array().is_some_and(|p| p.iter().any(|p| p["root"].as_str() == root.to_str())))
    });
    let free = stage.session_infos().first().is_some_and(|s| s.home.is_none());
    stage.expect("creating a project does not file the session", free);
    stage.key("ctrl-shift-m");
    stage.type_text("no-such-project-92847");
    stage.shot("empty-project-search");
    stage.key("enter");
    let still_free = stage.session_infos().first().is_some_and(|s| s.home.is_none());
    stage.expect("an empty search cannot move the session", still_free);
    stage.key("ctrl-a");
    stage.type_text("Picker Project");
    stage.shot("project-search");
    stage.key("enter");
    stage.wait_until("Enter files the session in the matching project", SOON, |stage| stage.session_infos().first().is_some_and(|s| s.home.as_ref().is_some_and(|p| p.as_path() == root)));
    stage.type_line("cd /tmp; echo picker-cwd-changed");
    stage.wait_until("cd changes cwd and preserves explicit home", SOON, |stage| stage.session_infos().first().is_some_and(|s| s.cwd.as_path() == std::path::Path::new("/tmp") && s.home.as_ref().is_some_and(|p| p.as_path() == root)));
    stage.key("ctrl-shift-m");
    stage.type_text("No project");
    stage.shot("no-project-search");
    stage.key("enter");
    stage.wait_until("No project unfiles the session", SOON, |stage| stage.session_infos().first().is_some_and(|s| s.home.is_none()));
    stage.key("ctrl-shift-m");
    stage.type_text("Picker Project");
    // The shared Command component clears a nonempty query before dismissal.
    stage.key("escape");
    stage.key("escape");
    let cancelled = stage.session_infos().first().is_some_and(|s| s.home.is_none());
    stage.expect("Escape cancels a matching project without moving", cancelled);
    stage.type_line("echo picker-input-restored");
    stage.wait_for_screen("terminal receives input after the picker closes", 1, "picker-input-restored", SOON);
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, SOON);
}
