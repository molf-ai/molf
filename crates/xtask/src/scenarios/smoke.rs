//! `smoke` — from `research/assembly/spike/scripts/smoke.sh`.
//!
//! The shortest walk through everything that must hold together: panels, a
//! split, tabs, a detached window, then the two crashes that matter — the
//! window's and the daemon's — and what comes back after each.
//!
//! Only what is visible from outside is asserted: the CLI's answers, which
//! processes live, which files exist. What the window draws is in the
//! screenshots, for eyes (TS4).

use std::time::Duration;

use super::{PLAIN_SHELL, Scenario};
use crate::scenario::{Stage, all_running};

pub const SCENARIO: Scenario = Scenario {
    name: "smoke",
    source: "assembly/spike/scripts/smoke.sh",
    checks: "panels, split, tabs, detach, kill -9 of the window and of the daemon, restore",
    spec: "windowing.md acceptance 1–4, daemon.md acceptance 1, 3–5",
    plan: &[
        "`molf status` before anything: reports no daemon and starts none (daemon.md 1)",
        "launch the window in the repository; it starts the daemon itself",
        "type a marked `echo` into the first terminal",
        "ctrl-shift-b (projects), ctrl-shift-g (git) → screenshot",
        "ctrl-shift-d (split right), type into the new terminal, ctrl-shift-t (new tab) → screenshot",
        "`molf list`: three running sessions",
        "ctrl-shift-n (detach the active tab) → a second window, screenshot",
        "`windows.json` is written to the state directory",
        "kill -9 the window: the daemon and all three sessions stay (daemon.md 3)",
        "launch again: both windows come back, no session is added (windowing.md 4) → screenshot",
        "kill -9 the window and the daemon; launch: windows come back, sessions return as metadata \
         with clean shells (D62) → screenshot",
        "the marked output is in no file of the config, state or runtime directories (D62)",
        "`molf stop` with the window open: the daemon goes and is not started again (daemon.md 5)",
    ],
    run: Some(run),
    needs_app: true,
};

/// A cold debug build on a loaded machine: fonts, the daemon, the first frame.
const WINDOW: Duration = Duration::from_secs(30);
const SOON: Duration = Duration::from_secs(10);
/// One the window opens with, one from the split, one from the new tab.
const SESSIONS: usize = 3;

fn run(stage: &mut Stage) {
    // Unique per run, so that a match can only be this run's output.
    let marker = format!("molf-smoke-marker-{}", std::process::id());
    let repository = crate::paths::workspace();
    let repository = repository.to_string_lossy();

    stage.write_config("daemon.json", PLAIN_SHELL);

    let before = stage.cli(&["status"]);
    stage.expect_eq("`status` without a daemon exits 1", before.code, Some(1));
    stage.expect("`status` did not start a daemon", stage.daemon_pid().is_none());

    let first = stage.launch("window-1", &["--cwd", &repository]);
    let window = stage.window_of(first, WINDOW);
    stage.wait_until("the window started a daemon", SOON, |stage| stage.daemon_pid().is_some());
    stage.focus(&window);
    stage.settle(800);
    stage.type_line(&format!("echo {marker}"));
    stage.settle(500);

    stage.key("ctrl-shift-b");
    stage.settle(400);
    stage.key("ctrl-shift-g");
    stage.settle(1200);
    stage.shot("panels");

    stage.key("ctrl-shift-d");
    stage.settle(1000);
    stage.type_line("cd /tmp && ls | head -3");
    stage.settle(800);
    stage.key("ctrl-shift-t");
    stage.settle(800);
    stage.shot("split-and-tabs");

    let listed = stage.sessions();
    stage.expect_eq("three sessions are listed", listed.len(), SESSIONS);
    stage.expect("all of them run", all_running(&listed));

    stage.key("ctrl-shift-n");
    stage.wait_until("the detached tab has a window of its own", SOON, |stage| stage.windows_of(first).len() == 2);
    // The dash is matched loosely: GPUI writes UTF-8 into the legacy WM_NAME,
    // which xdotool reads as Latin-1, so the em dash is not an em dash there.
    stage.window_named("^molf .+ 2$", SOON);
    stage.shot("detached");

    let layout = stage.dirs().state.join("windows.json");
    stage.wait_until("windows.json is written", SOON, |_| layout.is_file());

    // ── the window crashes ────────────────────────────────────────────────
    let daemon = stage.daemon_pid();
    stage.kill9(first);
    stage.settle(500);
    let alive = stage.is_alive(first);
    stage.expect("window-1 is gone", !alive);
    stage.expect("the daemon is the same process as before the crash", daemon.is_some() && stage.daemon_pid() == daemon);
    let survived = stage.sessions();
    stage.expect_eq("the sessions outlive the window", survived.len(), SESSIONS);
    stage.expect("and still run", all_running(&survived));

    let second = stage.launch("window-2", &[]);
    stage.window_of(second, WINDOW);
    stage.wait_until("both windows are restored", SOON, |stage| stage.windows_of(second).len() == 2);
    stage.settle(1500);
    stage.shot("restored");
    let adopted = stage.sessions();
    stage.expect_eq("restoring adopts the sessions and adds none", adopted.len(), SESSIONS);

    // ── the daemon crashes ────────────────────────────────────────────────
    stage.kill9(second);
    stage.kill9_daemon();
    let third = stage.launch("window-3", &[]);
    stage.window_of(third, WINDOW);
    stage.wait_until("a new daemon serves the restored window", SOON, |stage| {
        stage.daemon_pid().is_some_and(|pid| Some(pid) != daemon)
    });
    stage.wait_until("both windows are back after the daemon's crash", SOON, |stage| stage.windows_of(third).len() == 2);
    stage.settle(1500);
    stage.shot("after-daemon-crash");
    let returned = stage.sessions();
    stage.expect_eq("the sessions return as metadata (D62)", returned.len(), SESSIONS);

    // The marker went through the pty and onto the screen. Nothing of it may
    // have reached the disk — not before the crashes, not while restoring.
    let leaked = stage.files_mentioning(&marker);
    for file in &leaked {
        stage.note(&format!("terminal output found in {}", file.display()));
    }
    stage.expect("terminal output is in no file the application wrote", leaked.is_empty());

    // ── a stop is a stop ──────────────────────────────────────────────────
    stage.expect("a daemon is running before `stop`", stage.daemon_pid().is_some());
    let stopped = stage.cli(&["stop"]);
    stage.expect_eq("`stop` exits 0", stopped.code, Some(0));
    stage.wait_until("the daemon is gone", SOON, |stage| stage.daemon_pid().is_none());
    stage.settle(2500);
    stage.expect("the open window did not start it again", stage.daemon_pid().is_none());
    let alive = stage.is_alive(third);
    stage.expect("and is still open itself", alive);
    stage.shot("stopped");
}
