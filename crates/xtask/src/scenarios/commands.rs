//! K12/P40 and the theme-menu regression: drive real commands through the
//! modal controls and inspect their effects on sessions, placement and config.
use std::time::Duration;
use serde_json::Value;
use super::{PLAIN_SHELL, Scenario};
use crate::scenario::Stage;

pub const SCENARIO: Scenario = Scenario {
    name: "commands",
    source: "spec K12, P40; owner feedback on theme checkmarks",
    checks: "command palette, session search/bring, theme selection and focus restoration",
    spec: "keymap.md acceptance 6, projects.md P40",
    plan: &[
        "fuzzy command search executes Split right in the original workspace",
        "disabled viewer actions remain visible; Escape clears before closing",
        "theme selection applies the matching mode and the menu marks the active theme",
        "search a session by title, switch to its window, then bring it here",
    ],
    run: Some(run),
    needs_app: true,
};
const SOON: Duration = Duration::from_secs(10);

fn palette(stage: &mut Stage, query: &str) {
    stage.key("ctrl-shift-p");
    stage.type_text(query);
    stage.settle(200);
}

fn state(stage: &Stage) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(stage.dirs().state.join("windows.json")).ok()?).ok()
}

fn theme(stage: &Stage, mode: &str, name: &str) -> bool {
    let Some(text) = std::fs::read(stage.dirs().config.join("settings.json")).ok() else { return false };
    let Ok(settings) = serde_json::from_slice::<Value>(&text) else { return false };
    settings["appearance"]["mode"] == mode && settings["appearance"][mode] == name
}

fn run(stage: &mut Stage) {
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("commands-app", &["--cwd", "/tmp"]);
    let first = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&first);
    stage.settle(700);
    stage.type_line(r#"printf '\033]0;Alpha Needle\007'"#);
    palette(stage, "splrt");
    stage.shot("fuzzy-split");
    stage.key("enter");
    stage.wait_until("the palette split created a second session", SOON, |stage| stage.sessions().len() == 2);
    stage.type_line("printf 'split-%s\\n' focused");
    stage.wait_for_screen("the new terminal receives keyboard input", 2, "split-focused", SOON);
    palette(stage, "viewer::ShowPreview");
    stage.shot("unavailable-command");
    stage.key("enter");
    stage.key("escape");
    stage.shot("query-cleared");
    stage.key("escape");
    stage.type_line("printf 'cancel-%s\\n' restored");
    stage.wait_for_screen("Escape restores terminal focus", 2, "cancel-restored", SOON);

    palette(stage, "Theme: Catppuccin Latte");
    stage.key("enter");
    stage.wait_until("choosing a light theme activates light mode", SOON, |stage| theme(stage, "light", "Catppuccin Latte"));
    stage.shot("light-theme");
    palette(stage, "Theme: Catppuccin Mocha");
    stage.key("enter");
    stage.wait_until("choosing a dark theme activates dark mode", SOON, |stage| theme(stage, "dark", "Catppuccin Mocha"));
    if let Some(frame) = stage.geometry(&first) {
        stage.click((frame.x + frame.width - 104, frame.y + 17), 1);
        stage.settle(250);
        stage.shot("theme-menu");
        stage.click((frame.x + frame.width - 85, frame.y + 184), 1);
        stage.wait_until("the theme menu activates the selected light theme", SOON, |stage| theme(stage, "light", "Catppuccin Latte"));
        stage.click((frame.x + frame.width - 104, frame.y + 17), 1);
        stage.shot("single-theme-checkmark");
        stage.key("escape");
    }

    stage.key("ctrl-shift-space");
    stage.type_text("Alpha Needle");
    stage.settle(250);
    stage.shot("session-by-title");
    stage.key("enter");
    stage.type_line("printf 'switch-%s\\n' first");
    stage.wait_for_screen("the switcher finds a session by its live title", 1, "switch-first", SOON);
    stage.key("ctrl-shift-n");
    stage.wait_until("the selected session detaches", SOON, |stage| stage.windows_of(app).len() == 2);
    stage.focus(&first);
    stage.settle(500);
    stage.key("ctrl-shift-space");
    stage.type_text("Alpha Needle");
    stage.settle(250);
    stage.shot("before-bring");
    stage.key("secondary-enter");
    stage.wait_until("Bring selected returns the session and closes its empty window", SOON, |stage| stage.windows_of(app).len() == 1);
    stage.wait_until("both tabs belong to the original window", SOON, |stage| {
        state(stage).is_some_and(|state| state["windows"].as_array().is_some_and(|windows| windows.len() == 1 && windows[0]["tabs"].as_array().is_some_and(|tabs| tabs.len() == 2)))
    });
    stage.type_line("printf 'bring-%s\\n' first");
    stage.wait_for_screen("the brought session receives input", 1, "bring-first", SOON);
    stage.shot("brought-back");
}
