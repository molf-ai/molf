//! Scenarios of TS8 that are registered and not written yet.
//!
//! The steps are what the tooling alone can already say about them: taken
//! from the spike's script where there was one, and from the acceptance list
//! of the specification where there was not. They wait for the part of the
//! window they drive. Two of the spikes' checks are deliberately *not* carried
//! over, because v1 forbids what they tested (TS6): "the agent moves the
//! session's home by itself" and "input is just bytes".

use super::Scenario;

const fn planned(
    name: &'static str,
    source: &'static str,
    checks: &'static str,
    spec: &'static str,
    plan: &'static [&'static str],
) -> Scenario {
    Scenario { name, source, checks, spec, plan, run: None, needs_app: true }
}

pub const DRAG: Scenario = planned(
    "drag",
    "assembly/spike/scripts/drag.sh (+ tearoff.sh)",
    "a tab by mouse into a pane, out of the window, and back; the process stays alive",
    "windowing.md acceptance 1–3",
    &[
        "launch in /tmp; start `top` in the first tab; ctrl-shift-t, ctrl-shift-d → two panes, three tabs",
        "drag the `top` tab from the first strip into the second pane (points from the window's geometry) → screenshot",
        "`molf list`: same ordinals, all running — the move restarted nothing",
        "drag a tab out past the window's edge → a window titled `molf — 2` at the drop point → screenshot",
        "drag its only tab back into a pane of the first window → the second window closes by itself → screenshot",
        "`molf list` unchanged; `windows.json` has one window again",
    ],
);

pub const DND: Scenario = planned(
    "dnd",
    "assembly/spike/scripts/dnd.sh",
    "a panel by its header into another dock; a tab onto a pane's edge",
    "windowing.md (docks, drop zones)",
    &[
        "launch in /tmp; ctrl-shift-b opens the projects panel in the left dock",
        "drag the panel's header into the right band, screenshot of the hover → the panel is in the right dock",
        "the move is written to `settings.json`/`windows.json`, comments of an existing file intact",
        "ctrl-shift-t; drag the second tab onto the bottom edge of the pane, screenshot of the hover → split down",
        "drag the first tab into the lower pane's strip → it joins that strip",
        "`molf list` unchanged throughout → final screenshot",
    ],
);

pub const LIST: Scenario = planned(
    "list",
    "assembly/spike/scripts/list.sh",
    "a project made in a dialog, the picker, `cd` without consequences, rename, a closed tab, a row per window",
    "projects.md acceptance 1–3, 6",
    &[
        "pin /bin/sh in `daemon.json`; launch in the repository → one free session, no project → screenshot",
        "ctrl-shift-o: the New project dialog, prefilled with the repository root → screenshot; enter",
        "the project exists and the session is still free (a project files nothing by itself) → screenshot",
        "ctrl-shift-m, type the project's name, enter → the session is filed under it → screenshot",
        "`cd /tmp` in the shell → the row's second line shows /tmp; home and project do not change → screenshot",
        "ctrl-shift-b, f2, type a name, enter → renamed; `molf list` shows the name → screenshot",
        "ctrl-shift-w → the tab closes, the session stays listed as not shown and keeps running (D23) → screenshot",
        "enter on its row → it opens again in this window → screenshot",
        "ctrl-shift-t → the new terminal inherits the project",
        "drag its list row out of the window → a second window; the list shows `window 2` on that row → screenshot",
        "`molf spawn --cwd /tmp` → the session appears in the list as a hidden tab (projects.md 3)",
    ],
);

pub const AGENT: Scenario = planned(
    "agent",
    "assembly/spike/scripts/agent.sh",
    "a stand-in `claude`/`codex`: state dot and line by hooks, a name from the prompt, the manual home unchanged",
    "projects.md P35, acceptance 1, 4–5; daemon.md DM15",
    &[
        "put `crates/xtask/fixtures/fake-bin` first in PATH (`Stage::prepend_path`), so the shim resolves the stand-in",
        "launch; file the session under a project by hand (as in `list`)",
        "ctrl-shift-b; type `claude`, enter → the stand-in walks a short turn through its hooks",
        "screenshot while it works; `molf list` names the agent in the session's row",
        "screenshot while it waits for permission (the attention state, and a notification on the private bus only)",
        "screenshot after `Stop` (finished, unseen) and again once the session is focused (seen, P36)",
        "the session's name comes from the prompt (`fix the tests`) when `projects.names_from_prompt` is on",
        "the session's home is the project chosen by hand, before and after: an agent never moves it (D56)",
        "repeat with `codex`; an event the adapter has no hook for shows `unknown`, not an invented state",
        "FAKE_AGENT_LATE=1: a hook that arrives after the agent exited does not touch the new shell (projects.md 5)",
    ],
);

pub const TRAFFIC: Scenario = planned(
    "traffic",
    "remote/spike/scripts/traffic.sh",
    "every traffic measurement: what the screen-update protocol carries next to the raw pty bytes",
    "protocol.md acceptance 2, TS7",
    &[
        "no display needed beyond the stage's own: drive sessions through `molf spawn -- sh -c …` and a counting client",
        "flood: `seq 1 200000`",
        "build-shaped: 4000 `Compiling` lines at once",
        "trickle: 40 lines, one every 50 ms; the same at a phone's pace (250 ms between updates)",
        "worst case: the whole screen redrawn 300 times; the same at a phone's pace",
        "per run: pty bytes, wire bytes in both encodings, updates, resyncs, backlog high-water mark → `OUT/traffic.json`",
        "numbers are recorded, not asserted: a regression is judged against the baseline of one machine (TS7)",
    ],
);

pub const MEASURE: Scenario = planned(
    "measure",
    "assembly/spike/scripts/measure.sh",
    "memory, threads, rest, output throughput",
    "TS7",
    &[
        "launch in /tmp; after the first frame: RSS and threads of the window and of the daemon (/proc/<pid>/status)",
        "idle, one session: CPU ticks of both processes over 5 s (/proc/<pid>/stat)",
        "ctrl-shift-t × 19 → 20 sessions: RSS, threads, idle ticks again",
        "TS7's main profile: 2 windows, 3 visible panes, 6 sessions, 10 000 lines of scrollback each",
        "flood `seq 1 200000` into the active tab: ticks of both processes over the flood → screenshot",
        "cold and warm start: launch → first window visible (`Stage::window_of`), five runs each",
        "everything into `OUT/measure.json` with the machine and versions; recorded, not asserted (TS7)",
    ],
);

pub const TERMINAL: Scenario = planned(
    "terminal",
    "new",
    "selection, paste, search, a link, shell integration",
    "terminal.md acceptance 3–7",
    &[
        "launch with /bin/sh pinned; `echo alpha beta gamma`",
        "double-click `beta` (point from the window's geometry), ctrl-shift-c, ctrl-shift-v → the prompt holds `beta` → screenshot",
        "paste three lines → the confirmation appears → screenshot; enter accepts",
        "`seq 1 2000`; ctrl-shift-f, type `1234`, → the match is on screen and highlighted → screenshot; enter, escape",
        "`echo https://example.com`; ctrl + hover underlines it → screenshot (the click's browser is not asserted)",
        "OSC 8 link by printf → same",
        "relaunch with the default shell and integration on: `cd /tmp` → the list row shows /tmp within 500 ms → screenshot",
        "with `terminal.shell_integration: false`: the same within 4 s, read from /proc",
        "the marked output of every step is in no file the application wrote (D62)",
    ],
);

pub const KEYS: Scenario = planned(
    "keys",
    "new",
    "keyboard parity: scenario 5 of windowing.md without the mouse",
    "windowing.md acceptance 5–7, keymap.md acceptance 8",
    &[
        "launch in /tmp; start `top`",
        "ctrl-shift-d → a second pane; ctrl-shift-left → focus back in the first",
        "ctrl-shift-alt-right → the `top` tab moves to the right pane, still running → screenshot",
        "ctrl-shift-n → the tab gets a window `molf — 2` → screenshot",
        "the command palette (ctrl-shift-p), `move tab to window`, enter → the tab is back and window 2 closed → screenshot",
        "ctrl-pagedown / ctrl-pageup walk the strip in a circle; alt-3 selects the third; ctrl-shift-pagedown moves a tab",
        "three panes 2×1+1: ctrl-shift-right from the lower left goes to the right pane, not the upper left (geometry, W24)",
        "after every step `molf list` shows the same ordinals, all running",
    ],
);

pub const VIEWING: Scenario = planned(
    "viewing",
    "new",
    "Files opens text/Markdown outside Git; file, diff and Markdown follow changes without jumps; a stale Stage never \
     takes the new file; the address is restored without content being written",
    "viewing.md, git.md acceptance 4, 6, 8; state.md",
    &[
        "prepare `OUT/fixture`: a plain folder with `notes.md` and `long.txt`, and a git repository with one modified file",
        "launch in the plain folder; open Files, open `long.txt` → screenshot; open `notes.md` → source and preview",
        "scroll `long.txt` to the middle; append to it from outside (atomic save) → the view follows, the viewport stays",
        "launch in the repository; ctrl-shift-g; open the diff of the modified file → screenshot",
        "change the file from outside with the same porcelain status → the open diff updates (git.md 8)",
        "change the file between selecting it and pressing Stage → stale is shown, the new content is not staged (git.md 4)",
        "delete the open file → a Missing state, not an empty viewer → screenshot",
        "kill -9 the window, launch → the same viewers at the same addresses; `windows.json` holds addresses only — a \
         marker from the file's text is in no state file",
    ],
);

pub const SETTINGS: Scenario = planned(
    "settings",
    "new",
    "the settings and keybindings windows: an edit is written to the file with comments kept, a reset removes the line",
    "settings.md acceptance, keymap.md acceptance 2, 3, 7",
    &[
        "write `settings.json` and `keymap.json` with comments (`Stage::write_config`)",
        "launch; ctrl-, opens Settings → screenshot; change the terminal font size",
        "`settings.json` has the new value and every comment it had (read back from the config directory)",
        "reset the value → the line is gone from the file, the comments are not",
        "open the keybindings window from the palette; rebind Split right to ctrl-shift-x → a line in `keymap.json`",
        "ctrl-shift-x splits (`molf list` gains a session); ctrl-shift-d no longer does",
        "bind ctrl-shift-x to a second command in the same context → the conflict is shown → screenshot",
        "Reset → the line is removed and ctrl-shift-d splits again, with no restart",
        "a broken `keymap.json` written from outside → two problems with places; the other lines keep working",
        "`daemon.json` edited through the window goes through the daemon; two windows with different themes leave it alone",
    ],
);
