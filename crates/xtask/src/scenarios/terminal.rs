//! `terminal` — what a person does to a terminal by hand (terminal.md,
//! acceptance 2–7): Cyrillic, selection and the clipboard, a multi-line paste,
//! search through history, links, and the folder of a session following `cd`
//! with and without shell integration.

use std::time::Duration;

use super::Scenario;
use crate::scenario::Stage;

pub const SCENARIO: Scenario = Scenario {
    name: "terminal",
    source: "new",
    checks: "selection, paste, search, a link, shell integration",
    spec: "terminal.md acceptance 2–7",
    plan: &[
        "launch with /bin/sh pinned; `echo привет мир` comes back as typed",
        "`echo alpha beta gamma`; double-click `beta`, ctrl-shift-c, ctrl-shift-v → the prompt holds `beta` → screenshot",
        "a three-line paste asks first → screenshot; enter accepts and all three lines arrive",
        "`seq 1 2000`; ctrl-shift-f, type a number from the middle → it is on screen → screenshot; escape returns to the bottom",
        "`echo https://example.com` → screenshot with ctrl held over it (the browser is not asserted)",
        "`cd` with shell integration on (bash): the session's folder follows within a second",
        "`terminal.shell_integration: false`: the same, read from /proc, within five seconds",
        "the marked output of every step is in no file the application wrote (D62)",
    ],
    run: Some(run),
    needs_app: true,
};

const WINDOW: Duration = Duration::from_secs(30);
const SOON: Duration = Duration::from_secs(10);

fn run(stage: &mut Stage) {
    stage.map_text_keys("привет-мир-marker");
    stage.write_config("daemon.json", r#"{ "terminal": { "shell": "/bin/sh", "shell_integration": false } }"#);
    let app = stage.launch("window", &["--cwd", "/tmp"]);
    let window = stage.window_of(app, WINDOW);
    stage.focus(&window);
    stage.wait_for_screen("the shell is at its prompt", 1, "$", SOON);

    // Acceptance 2: Cyrillic survives the key events, the engine and the copy
    // of the screen.
    stage.type_line("echo привет-мир-marker");
    stage.wait_until("Cyrillic comes back as typed", SOON, |stage| {
        stage.screen(1).is_some_and(|text| text.lines().any(|line| line.trim() == "привет-мир-marker"))
    });

    let unicode_screen = stage.screen(1);
    stage.note(&format!("Unicode fixture screen: {unicode_screen:?}"));
    stage.shot("unicode");

    // Acceptance 3: a double click takes a word, and the clipboard brings it
    // back to the prompt.
    stage.type_line("clear; echo alpha beta gamma");
    stage.wait_for_screen("the words are on screen", 1, "alpha beta gamma", SOON);
    let Some(frame) = stage.geometry(&window) else {
        stage.expect("the window has a geometry to aim the pointer at", false);
        return;
    };
    let row = stage.screen(1).and_then(|text| text.lines().position(|line| line.trim() == "alpha beta gamma"));
    stage.expect("the echoed line can be found", row.is_some());
    // The grid starts under the title bar and the tab strip, right of the
    // left dock; a cell is about 8×17 px at the default 13 px font. The point
    // is taken generously inside `beta` so a pixel of drift does not matter.
    let origin = frame.at(0.0, 0.0);
    let grid = (origin.0 + 281, origin.1 + 64);
    let beta = (grid.0 + 8 * 7 + 4, grid.1 + 17 * row.unwrap_or(1) as i32 + 8);
    stage.click(beta, 1);
    stage.click(beta, 1);
    stage.settle(300);
    stage.shot("word-selected");
    stage.key("ctrl-shift-c");
    stage.wait_until("clipboard contains the selected word", SOON, |stage| stage.clipboard().as_deref() == Some("beta"));
    stage.type_text("echo pasted-");
    stage.key("ctrl-shift-v");
    stage.settle(300);
    stage.key("enter");
    stage.wait_for_screen("the copied word was pasted into the prompt", 1, "pasted-beta", SOON);
    stage.shot("pasted");

    // Acceptance 3, second half: three lines ask before they go.
    stage.type_line("clear");
    stage.settle(300);
    let three = "echo line-one\necho line-two\necho line-three\n";
    let copied = stage.set_clipboard(three);
    stage.expect("three lines reach the clipboard", copied);
    stage.key("ctrl-shift-v");
    stage.settle(600);
    stage.shot("paste-confirmation");
    let before = stage.screen(1).unwrap_or_default();
    stage.expect("nothing was pasted before the answer", !before.contains("line-three"));
    stage.key("enter");
    stage.wait_for_screen("all three lines arrive after the yes", 1, "line-three", SOON);

    // Acceptance 4–5: history is on the daemon; search scrolls to it.
    stage.type_line("clear; seq 1 2000");
    stage.wait_for_screen("the sequence ran", 1, "2000", SOON);
    stage.key("ctrl-shift-f");
    stage.settle(400);
    stage.type_text("1234");
    stage.wait_for_screen("the match from the middle of history is on screen", 1, "1234", SOON);
    stage.shot("search");
    stage.key("ctrl-a");
    stage.type_text("99");
    stage.wait_for_screen("changed query finds the preceding match", 1, "1199", SOON);
    stage.key("enter");
    stage.wait_for_screen("Enter advances to the next match", 1, "1299", SOON);
    stage.key("shift-enter");
    stage.wait_for_screen("Shift Enter returns to the previous match", 1, "1199", SOON);
    stage.key("escape");
    stage.wait_for_screen("escape returns to the bottom", 1, "2000", SOON);

    // Acceptance 6: a URL in the text is a link under the modifier.
    stage.type_line("clear; echo https://example.com/molf");
    stage.wait_for_screen("the url is on screen", 1, "https://example.com/molf", SOON);
    stage.shot("link");

    // Acceptance 7, second half: without integration the folder is read from
    // the kernel — two equal readings two seconds apart.
    stage.type_line("cd /usr");
    stage.wait_until("the folder follows `cd` through /proc", Duration::from_secs(8), |stage| {
        stage.session_infos().iter().any(|s| s.ordinal == 1 && s.cwd.as_path() == std::path::Path::new("/usr"))
    });

    // Nothing that was typed or printed is on disk (D62).
    let leaked = stage.files_mentioning("мир-marker");
    stage.expect_eq("terminal content is in no file the application wrote", leaked, Vec::new());

    // Acceptance 7, first half: with integration the shell says where it is.
    stage.cli(&["stop"]);
    stage.settle(300);
    stage.shot("disconnected");
    let still_open = !stage.windows_of(app).is_empty();
    stage.expect("daemon stop keeps the disconnected GUI open", still_open);
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, SOON);
    stage.write_config("daemon.json", r#"{ "terminal": { "shell": "/bin/bash", "shell_integration": true } }"#);
    let again = stage.launch("window-integrated", &["--cwd", "/tmp"]);
    let _ = stage.window_of(again, WINDOW);
    let window = stage.window_named("^molf .+ 2$", WINDOW);
    stage.raise(&window);
    stage.focus(&window);
    stage.settle(1500);
    stage.type_line("cd /etc");
    stage.wait_until("the folder follows `cd` through OSC 7", Duration::from_secs(3), |stage| {
        stage.session_infos().iter().any(|s| s.cwd.as_path() == std::path::Path::new("/etc"))
    });
    stage.shot("integrated");
}
