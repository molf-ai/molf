//! `window` — from `research/remote/spike/scripts/window.sh`.
//!
//! The window on top of the daemon: output comes back from a copy of the
//! screen, the wheel and the scrollbar move through history that lives on the
//! daemon's side, a killed window costs the sessions nothing, and the next
//! window adopts them instead of starting its own.

use std::time::Duration;

use super::{PLAIN_SHELL, Scenario};
use crate::scenario::{Stage, all_running, ordinals};

pub const SCENARIO: Scenario = Scenario {
    name: "window",
    source: "remote/spike/scripts/window.sh",
    checks: "a window on the daemon: output, wheel, scrollbar, kill -9 of the window, adoption",
    spec: "daemon.md acceptance 3, protocol.md acceptance 3",
    plan: &[
        "launch the window; it starts the daemon out of its own executable",
        "print 500 lines of history → screenshot",
        "wheel up over the terminal → screenshot (history is served by the daemon)",
        "drag the scrollbar thumb from the bottom of its track to the top → screenshot held, screenshot released",
        "wheel down to the bottom → screenshot",
        "ctrl-shift-b → screenshot; ctrl-shift-d, ctrl-shift-t → screenshot",
        "`molf list`: three running sessions",
        "kill -9 the window: same daemon, same sessions, all running",
        "launch a second window: it adopts the sessions, none is added → screenshot",
        "ctrl-shift-q: the window closes by itself, the sessions stay (DM5)",
    ],
    run: Some(run),
    needs_app: true,
};

const WINDOW: Duration = Duration::from_secs(30);
const SOON: Duration = Duration::from_secs(10);

fn run(stage: &mut Stage) {
    let repository = crate::paths::workspace();
    let repository = repository.to_string_lossy();

    stage.write_config("daemon.json", PLAIN_SHELL);

    let first = stage.launch("window-1", &["--cwd", &repository]);
    let window = stage.window_of(first, WINDOW);
    stage.wait_until("the window started a daemon", SOON, |stage| stage.daemon_pid().is_some());
    let daemon = stage.daemon_pid();
    stage.focus(&window);
    stage.settle(800);
    stage.type_line(r#"seq 1 500 | sed "s/^/history line /""#);
    stage.settle(1500);
    stage.shot("output");

    // Every point is taken from where the window actually is. The script this
    // replaces knew the window "sits at (120,80)", and proved nothing on the
    // day it did not.
    let Some(frame) = stage.geometry(&window) else {
        stage.expect("the window has a geometry to aim the pointer at", false);
        return;
    };

    // Over the pane that has the output, and before anything splits it.
    let middle = frame.at(0.5, 0.5);
    stage.wheel(middle, -10);
    stage.settle(800);
    stage.shot("scrolled-back");

    // The bar sits on the right edge of the terminal pane. Press near the
    // bottom of its track, carry to the top, let go: the viewport must follow
    // the thumb and stay where it was dropped. Pressing below the track hits
    // nothing — which is how the first attempt at this proved nothing at all.
    let bar_x = frame.at(1.0, 0.0).0 - 6;
    let (bottom, top) = (frame.at(0.0, 0.85).1, frame.at(0.0, 0.15).1);
    stage.drag_begin((bar_x, bottom));
    stage.drag_to((bar_x, top));
    stage.shot("scrollbar-held");
    stage.drag_end();
    stage.settle(400);
    stage.shot("scrollbar-released");

    stage.wheel(middle, 15);
    stage.settle(600);
    stage.shot("back-at-the-bottom");

    stage.key("ctrl-shift-b");
    stage.settle(1200);
    stage.shot("panels");
    stage.key("ctrl-shift-d");
    stage.settle(1000);
    stage.key("ctrl-shift-t");
    stage.settle(1200);
    stage.shot("split-and-tab");

    let listed = stage.sessions();
    stage.expect_eq("three sessions are listed", listed.len(), 3);
    stage.expect("all of them run", all_running(&listed));

    // ── the window dies; the sessions must not ────────────────────────────
    stage.kill9(first);
    stage.settle(1000);
    stage.expect("the daemon is the same process as before", daemon.is_some() && stage.daemon_pid() == daemon);
    let survived = stage.sessions();
    stage.expect("all sessions still run", all_running(&survived));
    stage.expect("and they are the same sessions", !listed.is_empty() && ordinals(&survived) == ordinals(&listed));

    // ── a different process adopts them ───────────────────────────────────
    let second = stage.launch("window-2", &[]);
    let adopted_window = stage.window_of(second, WINDOW);
    stage.focus(&adopted_window);
    stage.settle(2000);
    stage.shot("adopted");
    let adopted = stage.sessions();
    stage.expect("adoption adds no session", !listed.is_empty() && ordinals(&adopted) == ordinals(&listed));
    stage.expect("and needs no new daemon", daemon.is_some() && stage.daemon_pid() == daemon);

    // ── Quit closes windows, not sessions (DM5) ───────────────────────────
    stage.key("ctrl-shift-q");
    stage.wait_exit(second, SOON);
    let after_quit = stage.sessions();
    stage.expect("the sessions outlive Quit", !listed.is_empty() && ordinals(&after_quit) == ordinals(&listed));
}
