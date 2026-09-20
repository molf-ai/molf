//! S7/S11/K3: real filesystem saves must update the running GUI.
use std::{fs, time::Duration};
use super::{PLAIN_SHELL, Scenario};
use crate::scenario::Stage;

pub const SCENARIO: Scenario = Scenario {
    name: "config",
    source: "spec S7/S11/K3",
    checks: "live settings and keymap reload, rename-save, invalid input and deletion",
    spec: "settings.md S7/S11, keymap.md K3",
    plan: &[
        "font and theme change in a running terminal without losing its session",
        "invalid JSON keeps the last valid configuration",
        "repeated rename-saves remain watched",
        "user shortcuts apply live; deleting the file restores defaults",
    ],
    run: Some(run),
    needs_app: true,
};
const SOON: Duration = Duration::from_secs(5);
const KEYMAP: &str = r#"{"bindings":[{"bindings":{"alt-f12":"workspace::NewTerminal","ctrl-shift-t":null}}]}"#;

fn replace(stage: &mut Stage, name: &str, text: &str) {
    stage.write_config("config.tmp", text);
    let result = fs::rename(stage.dirs().config.join("config.tmp"), stage.dirs().config.join(name));
    stage.wait_until("rename-save succeeds", SOON, |_| result.is_ok());
    stage.settle(500);
}

fn rows(stage: &mut Stage) -> Option<u32> {
    let path = stage.dirs().state.join("terminal-size");
    let _ = fs::remove_file(&path);
    stage.type_line(&format!("stty size > '{}'", path.display()));
    stage.wait_until("the terminal reports its size", SOON, |_| fs::read_to_string(&path).is_ok_and(|text| text.split_whitespace().count() == 2));
    fs::read_to_string(path).ok()?.split_whitespace().next()?.parse().ok()
}

fn run(stage: &mut Stage) {
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("config-app", &["--cwd", "/tmp"]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.settle(500);
    let original = rows(stage);
    replace(stage, "settings.json", r#"{"terminal":{"font_size":24},"appearance":{"mode":"dark","dark":"Catppuccin Mocha"}}"#);
    let larger = rows(stage);
    stage.wait_until("a larger font reduces terminal rows", SOON, |_| matches!((original, larger), (Some(a),Some(b)) if b < a));
    stage.shot("live-dark-font");
    replace(stage, "settings.json", "{");
    let invalid = rows(stage);
    stage.wait_until("invalid settings retain the last valid font", SOON, |_| invalid.is_some() && invalid == larger);
    stage.shot("invalid-settings");
    replace(stage, "settings.json", r#"{"terminal":{"font_size":13},"appearance":{"mode":"light","light":"Catppuccin Latte"}}"#);
    let restored = rows(stage);
    stage.wait_until("a second rename-save still updates the font", SOON, |_| original.is_some() && restored == original);
    stage.shot("live-light-font");
    replace(stage, "keymap.json", KEYMAP);
    stage.key("alt-f12");
    stage.wait_until("the new shortcut opens a terminal", SOON, |stage| stage.sessions().len() == 2);
    replace(stage, "keymap.json", "{");
    stage.key("alt-f12");
    stage.wait_until("invalid keymap retains the last valid shortcut", SOON, |stage| stage.sessions().len() == 3);
    replace(stage, "keymap.json", KEYMAP);
    stage.key("ctrl-shift-t");
    stage.settle(300);
    stage.wait_until("a null binding disables the default", SOON, |stage| stage.sessions().len() == 3);
    let removed = fs::remove_file(stage.dirs().config.join("keymap.json"));
    stage.wait_until("delete keymap succeeds", SOON, |_| removed.is_ok());
    stage.settle(500);
    stage.key("ctrl-shift-t");
    stage.wait_until("deletion restores the default shortcut", SOON, |stage| stage.sessions().len() == 4);
    stage.key("alt-f12");
    stage.settle(300);
    stage.wait_until("deletion removes the user shortcut", SOON, |stage| stage.sessions().len() == 4);
    // Once unbound, Alt+F12 belongs to the shell and may leave bytes in its line.
    stage.key("ctrl-c");
    replace(stage, "settings.json", r#"{"terminal":{"font_size":24},"appearance":{"mode":"dark"}}"#);
    let before_delete = rows(stage);
    stage.wait_until("the last terminal receives live font changes", SOON, |_| matches!((original, before_delete), (Some(a),Some(b)) if b < a));
    let removed = fs::remove_file(stage.dirs().config.join("settings.json"));
    stage.wait_until("delete settings succeeds", SOON, |_| removed.is_ok());
    stage.settle(500);
    let defaults = rows(stage);
    stage.wait_until("deleting settings restores the default font", SOON, |_| original.is_some() && defaults == original);
    stage.type_line("printf 'config-%s\\n' alive");
    stage.wait_for_screen("the live terminal still receives input", 4, "config-alive", SOON);
    stage.shot("defaults-restored");
}
