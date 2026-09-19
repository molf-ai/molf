//! `selftest` — the tooling against a program that is not ours.
//!
//! When a scenario fails, the first question is whose fault it is: the
//! window's, or the display, `xdotool` and the teardown underneath it
//! ("measure before you diagnose"). This drives ImageMagick's `display` — in
//! the nix shell for `import` anyway — through the same helpers, so the answer
//! takes ten seconds and no build of the application.

use std::time::Duration;

use super::Scenario;
use crate::scenario::Stage;

pub const SCENARIO: Scenario = Scenario {
    name: "selftest",
    source: "new (not in TS8: checks the framework, not the product)",
    checks: "display, launch, window search, focus, keys, pointer, screenshots, kill -9, teardown",
    spec: "—",
    plan: &[
        "launch ImageMagick `display` on the private Xvfb",
        "find its window by title, focus it, read its geometry",
        "move, click, wheel and drag inside it; press a key → screenshot",
        "kill -9; the process is gone and so is its window → screenshot",
    ],
    run: Some(run),
    needs_app: false,
};

fn run(stage: &mut Stage) {
    const TITLE: &str = "^xtask-selftest$";
    let viewer = stage.launch_program("display", "display", &["-title", "xtask-selftest", "logo:"]);
    // By title: `display` does not put `_NET_WM_PID` on its window, so the
    // search by pid that the scenarios use on molf finds nothing here.
    let window = stage.window_named(TITLE, Duration::from_secs(15));
    stage.focus(&window);
    let opened = stage.shot("opened");

    let frame = stage.geometry(&window);
    stage.expect("the window has a geometry", frame.is_some());
    if let Some(frame) = frame {
        stage.note(&format!("the window is {frame:?}"));
        stage.click(frame.at(0.5, 0.5), 1);
        // `display` answers a click with its menu; Escape puts it away again.
        stage.key("escape");
        stage.wheel(frame.at(0.5, 0.5), -2);
        stage.drag(frame.at(0.3, 0.3), frame.at(0.7, 0.7));
    }
    stage.key("ctrl-shift-t");
    let driven = stage.shot("driven");
    // `display` answers to all of the above by redrawing itself. Two equal
    // pictures would mean the input went nowhere — the failure this whole
    // scenario exists to tell apart from a broken window.
    let picture = |path: Option<std::path::PathBuf>| path.and_then(|path| std::fs::read(path).ok());
    let (opened, driven) = (picture(opened), picture(driven));
    stage.expect("the input changed what the program shows", opened.is_some() && opened != driven);

    stage.kill9(viewer);
    let alive = stage.is_alive(viewer);
    stage.expect("the program is gone after kill -9", !alive);
    stage.wait_until("and so is its window", Duration::from_secs(5), |stage| stage.windows_named(TITLE).is_empty());
    stage.shot("empty-display");
}
