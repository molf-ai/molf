//! What a scenario is given (TS8): a display nobody else draws on, directories
//! nobody else writes to, and helpers for everything the old bash scenarios
//! did with `xdotool`, `import`, `kill -9` and the CLI.
//!
//! Two rules shape the API:
//!
//! - **A helper never aborts the scenario.** It records a step — passed or
//!   failed, with the reason — and hands back something the next line can
//!   work with (`Window` may be "never appeared"; acting on it is one more
//!   recorded failure). A scenario therefore runs to its last screenshot.
//! - **Nothing waits without a deadline.** `xdotool search --sync` blocks
//!   forever on a window that never opens; here a search is polled, and every
//!   helper process is killed at its own deadline.
//!
//! Input goes through `xdotool` after `windowfocus`: there is no window
//! manager on Xvfb, so focus is set on the X server directly — synthetic keys
//! go nowhere without it (`research/terminal-engine`, п. 9).

// The helpers are the API of the twelve scenarios of TS8, and only some of
// those are written. When the last unused helper finds its scenario, this
// expectation fails and goes away with it.
#![expect(dead_code, reason = "helpers for scenarios that are registered and not written yet")]

mod observe;
mod journal;
mod keys;

use std::{
    fs::File,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};

use crate::{
    environment::{Audience, Environment},
    procs::{self, Finished, Group, Root},
};
use journal::Journal;

/// A helper process (`xdotool`, `import`) gets this long. They answer in
/// milliseconds; the deadline is for a display that has died.
const HELPER: Duration = Duration::from_secs(20);
/// The CLI's own patience with the daemon is 10 s (`cli.rs`); ours is longer,
/// so that its message arrives instead of our kill.
const CLI: Duration = Duration::from_secs(20);
/// Between key events. GPUI reads the modifier state with the key; pressed
/// faster than this, chords arrive as bare letters (from `smoke.sh`).
const KEY_DELAY_MS: &str = "120";
const TYPE_DELAY_MS: &str = "40";

pub struct Options {
    pub out: Option<PathBuf>,
    pub keep: bool,
    pub binary: PathBuf,
}

/// The three directories of A9, fresh for this run.
pub struct Dirs {
    pub config: PathBuf,
    pub state: PathBuf,
    pub runtime: PathBuf,
}

impl Dirs {
    /// The flags every role of `molf` takes, so that the window, the daemon it
    /// starts and the CLI all mean the same place.
    pub fn as_args(&self) -> Vec<String> {
        let text = |path: &Path| path.to_string_lossy().into_owned();
        vec![
            "--config-dir".into(),
            text(&self.config),
            "--state-dir".into(),
            text(&self.state),
            "--runtime-dir".into(),
            text(&self.runtime),
        ]
    }
}

/// An application the scenario started. A handle, not the process: the stage
/// owns every process, so that teardown has one order.
#[derive(Clone, Copy)]
pub struct AppId(usize);

struct App {
    name: String,
    /// `None` when the launch itself failed.
    group: Option<Group>,
}

/// An X11 window, or the fact that it never appeared.
#[derive(Clone, Debug, PartialEq)]
pub struct Window(Option<String>);

impl Window {
    pub fn exists(&self) -> bool {
        self.0.is_some()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Geometry {
    /// A point inside the window, given in fractions of its size — the scripts
    /// this replaces hard-coded pixels and broke with every layout change.
    pub fn at(&self, fx: f64, fy: f64) -> (i32, i32) {
        (self.x + (self.width as f64 * fx) as i32, self.y + (self.height as f64 * fy) as i32)
    }
}

/// What the CLI role answered.
pub struct Cli {
    /// `None`: it did not finish within its deadline, or could not start.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// One row of `molf list`.
pub struct SessionLine {
    pub ordinal: u32,
    pub text: String,
}

impl SessionLine {
    /// By the English catalogue's word for `Lifecycle::Running`. The CLI has
    /// no machine-readable output yet; when it gets one, this moves to it.
    pub fn is_running(&self) -> bool {
        self.text.to_lowercase().contains("running")
    }
}

/// Session rows of `molf list`: the lines that begin with an ordinal.
pub fn parse_sessions(stdout: &str) -> Vec<SessionLine> {
    stdout
        .lines()
        .filter_map(|line| {
            let ordinal = line.split_whitespace().next()?.parse().ok()?;
            Some(SessionLine { ordinal, text: line.trim().to_string() })
        })
        .collect()
}

/// "All of them run" about an empty list is true and says nothing: a list
/// that could not be read must not pass for a list of healthy sessions.
pub fn all_running(sessions: &[SessionLine]) -> bool {
    !sessions.is_empty() && sessions.iter().all(SessionLine::is_running)
}

/// Which sessions these are. An ordinal is a number within one run of the
/// daemon and not an identity (I4): equal lists mean "the same sessions" only
/// between two listings of the same daemon — check that separately.
pub fn ordinals(sessions: &[SessionLine]) -> Vec<u32> {
    sessions.iter().map(|session| session.ordinal).collect()
}

pub struct Stage {
    scenario: String,
    out: PathBuf,
    binary: PathBuf,
    dirs: Dirs,
    env: Vec<(String, String)>,
    path_prefix: Vec<PathBuf>,
    journal: Journal,
    shots: u32,
    // Dropped in this order: applications first, then whatever still runs out
    // of the root, then the buses and the display they all used.
    apps: Vec<App>,
    root: Root,
    environment: Environment,
}

impl Stage {
    pub fn open(scenario: &str, options: &Options) -> Result<Stage> {
        for tool in ["Xvfb", "dbus-daemon", "xdotool", "import"] {
            if procs::on_path(tool).is_none() {
                anyhow::bail!("{tool} is not on PATH — run inside `nix develop` (A14)");
            }
        }

        let out = match &options.out {
            // A directory the person named is theirs: files in it are
            // overwritten one by one, never the directory wiped.
            Some(out) => out.clone(),
            None => {
                let out = crate::paths::workspace().join("out").join(scenario);
                let _ = std::fs::remove_dir_all(&out);
                out
            }
        };
        std::fs::create_dir_all(&out).with_context(|| format!("could not create {}", out.display()))?;
        let out = out.canonicalize()?;

        let root = Root::create("molf-x", options.keep)?;
        let dirs = Dirs {
            config: root.path().join("config"),
            state: root.path().join("state"),
            runtime: root.path().join("runtime"),
        };
        for dir in [&dirs.config, &dirs.state, &dirs.runtime] {
            std::fs::create_dir_all(dir)?;
        }

        let environment = Environment::start(1600, 1000, Audience::Nobody)?;
        let mut journal = Journal::open(out.join(format!("{scenario}.log")));
        journal.note(&format!(
            "scenario {scenario}: display {}, directories {}",
            environment.display.name,
            root.path().display()
        ));

        Ok(Stage {
            scenario: scenario.to_string(),
            out,
            binary: options.binary.clone(),
            dirs,
            env: Vec::new(),
            path_prefix: Vec::new(),
            journal,
            shots: 0,
            apps: Vec::new(),
            root,
            environment,
        })
    }

    // ── environment ────────────────────────────────────────────────────────

    pub fn out(&self) -> &Path {
        &self.out
    }

    pub fn dirs(&self) -> &Dirs {
        &self.dirs
    }

    /// A file in the config directory, written before the launch that should
    /// read it (`daemon.json`, `settings.json`, `keymap.json`).
    pub fn write_config(&mut self, file: &str, contents: &str) {
        let path = self.dirs.config.join(file);
        let written = std::fs::write(&path, contents).map_err(|error| error.to_string());
        self.journal.step(&format!("write {file}"), written);
    }

    /// For every later launch and CLI call.
    pub fn set_env(&mut self, name: &str, value: &str) {
        self.env.push((name.to_string(), value.to_string()));
    }

    /// Puts `dir` in front of `PATH` for every later launch — how the stand-in
    /// agents are found before the real ones.
    pub fn prepend_path(&mut self, dir: &Path) {
        self.path_prefix.push(dir.to_path_buf());
    }

    fn apply_env(&self, command: &mut Command) {
        self.environment.apply(command);
        if !self.path_prefix.is_empty() {
            let inherited = std::env::var_os("PATH").unwrap_or_default();
            let joined = std::env::join_paths(self.path_prefix.iter().cloned().chain(std::env::split_paths(&inherited)));
            if let Ok(path) = joined {
                command.env("PATH", path);
            }
        }
        for (name, value) in &self.env {
            command.env(name, value);
        }
    }

    // ── steps ──────────────────────────────────────────────────────────────

    pub fn note(&mut self, text: &str) {
        self.journal.note(text);
    }

    /// An assertion: one step, passed or failed.
    pub fn expect(&mut self, label: &str, holds: bool) -> bool {
        self.journal.step(label, if holds { Ok(()) } else { Err("does not hold".into()) })
    }

    pub fn expect_eq<T: PartialEq + std::fmt::Debug>(&mut self, label: &str, got: T, want: T) -> bool {
        let outcome = if got == want { Ok(()) } else { Err(format!("got {got:?}, expected {want:?}")) };
        self.journal.step(label, outcome)
    }

    /// Polls `probe` until it holds. One step: passed when it held in time.
    pub fn wait_until(&mut self, label: &str, within: Duration, mut probe: impl FnMut(&mut Stage) -> bool) -> bool {
        let started = Instant::now();
        loop {
            if probe(self) {
                return self.journal.step(label, Ok(()));
            }
            if started.elapsed() >= within {
                return self.journal.step(label, Err(format!("not within {within:?}")));
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// Time for the window to draw what the last input caused. There is no
    /// "frame presented" signal to wait on from outside (TS, open question 3),
    /// so this is a plain pause — keep them short and few.
    pub fn settle(&mut self, millis: u64) {
        thread::sleep(Duration::from_millis(millis));
    }

    // ── applications ───────────────────────────────────────────────────────

    /// Starts the application with this run's directories. Its output goes to
    /// `OUT/<name>.log`.
    pub fn launch(&mut self, name: &str, args: &[&str]) -> AppId {
        let mut command = Command::new(&self.binary);
        command.args(args).args(self.dirs.as_args());
        #[cfg(target_os = "linux")]
        if std::env::var_os("MOLF_TRACE_TEST").is_some() {
            use std::os::unix::process::CommandExt;
            // Only explicitly opted-in fixture processes permit a sibling
            // profiler under Yama. The application itself never enables this.
            unsafe {
                command.pre_exec(|| {
                    if libc::prctl(libc::PR_SET_PTRACER, libc::PR_SET_PTRACER_ANY, 0, 0, 0) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        self.start(name, command)
    }

    /// Any other X11 program, without molf's flags — for checking the tooling
    /// itself against something that is certain to open a window.
    pub fn launch_program(&mut self, name: &str, program: &str, args: &[&str]) -> AppId {
        let mut command = Command::new(program);
        command.args(args);
        self.start(name, command)
    }

    fn start(&mut self, name: &str, mut command: Command) -> AppId {
        self.apply_env(&mut command);
        let log = self.out.join(format!("{name}.log"));
        let spawned = File::create(&log)
            .and_then(|out| Ok((out.try_clone()?, out)))
            .map_err(anyhow::Error::from)
            .and_then(|(out, err)| Group::spawn(name, command.stdin(Stdio::null()).stdout(out).stderr(err)));
        let (group, outcome) = match spawned {
            Ok(group) => {
                let pid = group.pid();
                (Some(group), Ok(pid))
            }
            Err(error) => (None, Err(format!("{error:#}"))),
        };
        match &outcome {
            Ok(pid) => self.journal.step(&format!("launch {name} (pid {pid}, output in {name}.log)"), Ok(())),
            Err(reason) => self.journal.step(&format!("launch {name}"), Err(reason.clone())),
        };
        self.apps.push(App { name: name.to_string(), group });
        AppId(self.apps.len() - 1)
    }

    pub fn pid(&self, app: AppId) -> Option<u32> {
        self.apps[app.0].group.as_ref().map(Group::pid)
    }

    pub fn is_alive(&mut self, app: AppId) -> bool {
        self.apps[app.0].group.as_mut().is_some_and(|group| group.exited().is_none())
    }

    /// `kill -9`: what a crash looks like to everything else (DM, acceptance 3).
    pub fn kill9(&mut self, app: AppId) {
        let name = self.apps[app.0].name.clone();
        let outcome = match self.apps[app.0].group.as_mut() {
            Some(group) => {
                group.kill();
                Ok(())
            }
            None => Err("it never started".to_string()),
        };
        self.journal.step(&format!("kill -9 {name}"), outcome);
    }

    /// Waits for the application to end by itself; the step passes when it
    /// did. The exit code comes back for the scenario to judge.
    pub fn wait_exit(&mut self, app: AppId, within: Duration) -> Option<i32> {
        let name = self.apps[app.0].name.clone();
        let status = self.apps[app.0].group.as_mut().and_then(|group| group.wait_exit(within));
        let outcome = status.map(|_| ()).ok_or_else(|| format!("still running after {within:?}"));
        self.journal.step(&format!("{name} exits"), outcome);
        status.and_then(|status| status.code())
    }

    // ── the daemon and the CLI role ────────────────────────────────────────

    /// `molf status|list|stop|spawn …` against this run's directories. The
    /// step passes when the CLI ran to the end; what it answered is for the
    /// scenario to assert. The answer is quoted in the journal.
    pub fn cli(&mut self, args: &[&str]) -> Cli {
        let mut command = Command::new(&self.binary);
        command.args(args).args(self.dirs.as_args());
        self.apply_env(&mut command);
        let label = format!("molf {}", args.join(" "));
        match procs::run(&label, &mut command, CLI) {
            Ok(finished) => {
                let outcome = match finished.status {
                    Some(_) => Ok(()),
                    None => Err(format!("no answer within {CLI:?}")),
                };
                self.journal.step(&format!("{label} → exit {:?}", finished.code()), outcome);
                self.journal.quote("stdout", &finished.stdout);
                self.journal.quote("stderr", &finished.stderr);
                Cli { code: finished.code(), stdout: finished.stdout, stderr: finished.stderr }
            }
            Err(error) => {
                self.journal.step(&label, Err(format!("{error:#}")));
                Cli { code: None, stdout: String::new(), stderr: String::new() }
            }
        }
    }

    /// `molf list`, parsed into session rows.
    pub fn sessions(&mut self) -> Vec<SessionLine> {
        parse_sessions(&self.cli(&["list"]).stdout)
    }

    /// The daemon serving this run's runtime directory, found by its command
    /// line: it detaches from the window that starts it, so it is nobody's
    /// child.
    /// What a session shows right now, as text, read over the protocol as an
    /// observer: the screen of the person is neither resized nor scrolled by
    /// looking at it (DM10). `None` when there is no daemon or no such session.
    pub fn screen(&mut self, ordinal: u32) -> Option<String> {
        observe::screen(&self.dirs.runtime.join("daemon.sock"), ordinal)
    }

    /// Waits for text to be on a session's screen.
    pub fn wait_for_screen(&mut self, label: &str, ordinal: u32, needle: &str, within: Duration) -> bool {
        let needle = needle.to_string();
        self.wait_until(label, within, move |stage| stage.screen(ordinal).is_some_and(|text| text.contains(&needle)))
    }

    /// The daemon's list as the protocol gives it, for what `molf list` does
    /// not print (the live folder of a session, its agent's state).
    pub fn session_infos(&mut self) -> Vec<molf_proto::SessionInfo> {
        observe::sessions(&self.dirs.runtime.join("daemon.sock"))
    }

    pub fn daemon_pid(&self) -> Option<u32> {
        let runtime = &self.dirs.runtime;
        procs::processes(|args| {
            args.iter().any(|arg| arg == "--daemon") && args.iter().any(|arg| procs::mentions(arg, runtime))
        })
        .into_iter()
        .map(|(pid, _)| pid)
        .find(|pid| procs::pid_alive(*pid))
    }

    pub fn kill9_daemon(&mut self) {
        let outcome = match self.daemon_pid() {
            Some(pid) => {
                procs::kill_pid(pid);
                let deadline = Instant::now() + Duration::from_secs(5);
                while procs::pid_alive(pid) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(25));
                }
                if procs::pid_alive(pid) { Err(format!("pid {pid} survived SIGKILL")) } else { Ok(()) }
            }
            None => Err("no daemon is running out of this run's directories".to_string()),
        };
        self.journal.step("kill -9 daemon", outcome);
    }

    // ── windows ────────────────────────────────────────────────────────────

    fn xdotool(&self, args: &[&str]) -> Result<Finished> {
        let mut command = Command::new("xdotool");
        command.args(args).env("DISPLAY", &self.environment.display.name);
        procs::run("xdotool", &mut command, HELPER)
    }

    fn search(&self, criteria: &[&str]) -> Vec<Window> {
        let mut args = vec!["search", "--onlyvisible"];
        args.extend_from_slice(criteria);
        // Exit 1 is "nothing matched", not an error.
        self.xdotool(&args)
            .map(|found| found.stdout.lines().map(|id| Window(Some(id.trim().to_string()))).collect())
            .unwrap_or_default()
    }

    /// Every visible window of the application, in X's order. By pid and not
    /// by title: the previous window may still be closing, and by name we
    /// would attach to a corpse. No step is recorded.
    pub fn windows_of(&mut self, app: AppId) -> Vec<Window> {
        match self.pid(app) {
            Some(pid) => self.search(&["--pid", &pid.to_string()]),
            None => Vec::new(),
        }
    }

    /// The application's first window, waited for. One step.
    pub fn window_of(&mut self, app: AppId, within: Duration) -> Window {
        let name = self.apps[app.0].name.clone();
        self.await_window(&format!("a window of {name} appears"), within, |stage| stage.windows_of(app))
    }

    /// Every visible window whose title matches the regular expression. For
    /// programs that do not publish their pid on their windows (GPUI does).
    /// No step is recorded.
    pub fn windows_named(&mut self, pattern: &str) -> Vec<Window> {
        self.search(&["--name", pattern])
    }

    /// A window by a regular expression on its title (`^molf — 2$`), waited
    /// for. One step.
    pub fn window_named(&mut self, pattern: &str, within: Duration) -> Window {
        self.await_window(&format!("a window titled /{pattern}/ appears"), within, |stage| {
            stage.search(&["--name", pattern])
        })
    }

    fn await_window(&mut self, label: &str, within: Duration, mut look: impl FnMut(&mut Stage) -> Vec<Window>) -> Window {
        let started = Instant::now();
        loop {
            if let Some(window) = look(self).into_iter().next() {
                self.journal.step(label, Ok(()));
                return window;
            }
            if started.elapsed() >= within {
                self.journal.step(label, Err(format!("none within {within:?}")));
                return Window(None);
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// One `xdotool` call as one step.
    fn act(&mut self, label: &str, args: &[&str]) -> bool {
        let outcome = match self.xdotool(args) {
            Ok(finished) if finished.success() => Ok(()),
            Ok(finished) if finished.status.is_none() => Err(format!("xdotool did not return within {HELPER:?}")),
            Ok(finished) => Err(format!("xdotool: {}", finished.stderr.trim())),
            Err(error) => Err(format!("{error:#}")),
        };
        self.journal.step(label, outcome)
    }

    /// Keyboard focus, set on the X server directly: there is no window
    /// manager on Xvfb to do it.
    pub fn focus(&mut self, window: &Window) -> bool {
        match &window.0 {
            Some(id) => self.act("focus the window", &["windowfocus", "--sync", id]),
            None => self.journal.step("focus the window", Err("there is no window".into())),
        }
    }

    /// Raise before pointer input when restored windows overlap on Xvfb.
    pub fn raise(&mut self, window: &Window) -> bool {
        match &window.0 {
            Some(id) => self.act("raise the window", &["windowraise", id]),
            None => self.journal.step("raise the window", Err("there is no window".into())),
        }
    }

    /// Where the window is on the display. No step is recorded.
    pub fn geometry(&mut self, window: &Window) -> Option<Geometry> {
        let id = window.0.as_deref()?;
        let shell = self.xdotool(&["getwindowgeometry", "--shell", id]).ok()?.stdout;
        let value = |name: &str| -> Option<i32> {
            shell.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('=')?.trim().parse().ok())
        };
        Some(Geometry { x: value("X")?, y: value("Y")?, width: value("WIDTH")?, height: value("HEIGHT")? })
    }

    // ── input ──────────────────────────────────────────────────────────────

    /// Install fixture-only Unicode keysyms before the app reads the XKB map.
    /// xdotool's temporary mappings race the client's map notifications.
    pub fn map_text_keys(&mut self, text: &str) -> bool {
        let mut symbols: Vec<char> = text.chars().filter(|c| !c.is_ascii()).collect();
        symbols.sort_unstable();
        symbols.dedup();
        let mut query = Command::new("xmodmap");
        self.apply_env(&mut query);
        let output = match query.arg("-pke").output() {
            Ok(output) if output.status.success() => output,
            _ => return self.expect("read fixture keyboard map", false),
        };
        let keymap = String::from_utf8_lossy(&output.stdout);
        let unused: Vec<_> = keymap.lines().filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            value.trim().is_empty().then(|| key.trim().to_string())
        }).collect();
        if unused.len() < symbols.len() { return self.expect("enough unused fixture keycodes", false); }
        let mut command = Command::new("xmodmap");
        self.apply_env(&mut command);
        for (key, symbol) in unused.into_iter().zip(symbols) {
            command.arg("-e").arg(format!("{key} = U{:04X}", symbol as u32));
        }
        let success = command.output().is_ok_and(|output| output.status.success());
        self.expect("install stable Unicode fixture keysyms", success)
    }

    /// Types into whatever has the focus.
    pub fn type_text(&mut self, text: &str) -> bool {
        self.act(&format!("type {text:?}"), &["type", "--delay", TYPE_DELAY_MS, "--", text])
    }

    pub fn type_line(&mut self, text: &str) -> bool {
        self.type_text(text) && self.key("enter")
    }

    /// A chord in the keymap's spelling: `ctrl-shift-t`, `alt-3`, `enter`.
    pub fn key(&mut self, chord: &str) -> bool {
        let keysym = keys::to_xdotool(chord);
        self.act(&format!("press {chord}"), &["key", "--delay", KEY_DELAY_MS, &keysym])
    }

    pub fn mouse_move(&mut self, (x, y): (i32, i32)) -> bool {
        self.act(&format!("move the pointer to {x},{y}"), &["mousemove", &x.to_string(), &y.to_string()])
    }

    /// `button`: 1 left, 2 middle, 3 right.
    pub fn click(&mut self, at: (i32, i32), button: u8) -> bool {
        self.mouse_move(at) && self.act(&format!("click button {button}"), &["click", &button.to_string()])
    }

    /// The wheel over a point: negative `notches` scroll up (back in history).
    pub fn wheel(&mut self, at: (i32, i32), notches: i32) -> bool {
        let (button, direction) = if notches < 0 { ("4", "up") } else { ("5", "down") };
        let count = notches.unsigned_abs().to_string();
        self.mouse_move(at)
            && self.act(
                &format!("wheel {direction} × {count}"),
                &["click", "--repeat", &count, "--delay", "100", button],
            )
    }

    /// Presses the left button at `from` and nudges the pointer: a drag begins
    /// only once the pointer has left the press point by a few pixels.
    pub fn drag_begin(&mut self, from: (i32, i32)) -> bool {
        let pressed = self.mouse_move(from) && self.act("press the left button", &["mousedown", "1"]);
        self.settle(200);
        pressed && self.mouse_move((from.0 + 12, from.1 + 6))
    }

    /// Carries what is held to `to`, through a point just short of it: a drop
    /// target lights up on motion *inside* it, and one jump gives it none.
    pub fn drag_to(&mut self, to: (i32, i32)) -> bool {
        self.settle(200);
        let approached = self.mouse_move((to.0 - 40, to.1 - 20));
        self.settle(200);
        approached && self.mouse_move(to)
    }

    pub fn drag_end(&mut self) -> bool {
        self.settle(300);
        self.act("release the left button", &["mouseup", "1"])
    }

    /// Press at `from`, carry, release at `to`. Use the three halves instead
    /// to take a screenshot of the hover.
    pub fn drag(&mut self, from: (i32, i32), to: (i32, i32)) -> bool {
        // The button is released even when the carry failed: a held button
        // would poison every later step.
        let carried = self.drag_begin(from) && self.drag_to(to);
        self.drag_end() && carried
    }

    // ── observation ────────────────────────────────────────────────────────

    /// The whole display into `OUT/NN-label.png`. One step — "screenshots
    /// were saved" is an assertion like any other.
    /// Puts text on the X clipboard the way another application would, with
    /// `xclip` if the environment has it and `xsel` otherwise.
    pub fn set_clipboard(&mut self, text: &str) -> bool {
        use std::io::Write as _;
        for (program, args) in [("xclip", vec!["-selection", "clipboard"]), ("xsel", vec!["--clipboard", "--input"])] {
            let child = std::process::Command::new(program)
                .args(&args)
                .env("DISPLAY", &self.environment.display.name)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            if let Ok(mut child) = child {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                // xclip stays behind to own the selection; it is not waited for.
                std::thread::sleep(std::time::Duration::from_millis(200));
                self.note(&format!("clipboard set through {program}"));
                return true;
            }
        }
        false
    }

    /// Reads the current X clipboard without a GUI-specific inspection hook.
    pub fn clipboard(&mut self) -> Option<String> {
        for (program, args) in [("xclip", vec!["-selection", "clipboard", "-o"]), ("xsel", vec!["--clipboard", "--output"])] {
            let mut command = Command::new(program);
            command.args(args).env("DISPLAY", &self.environment.display.name);
            if let Ok(result) = procs::run(program, &mut command, HELPER) && result.success() { return Some(result.stdout); }
        }
        None
    }

    pub fn shot(&mut self, label: &str) -> Option<PathBuf> {
        self.shots += 1;
        let file = format!("{:02}-{label}.png", self.shots);
        let path = self.out.join(&file);
        let mut command = Command::new("import");
        command.args(["-window", "root"]).arg(&path).env("DISPLAY", &self.environment.display.name);
        let outcome = match procs::run("import", &mut command, HELPER) {
            Ok(finished) if finished.success() && path.is_file() => Ok(()),
            Ok(finished) => Err(format!("import: {}", finished.stderr.trim())),
            Err(error) => Err(format!("{error:#}")),
        };
        self.journal.step(&format!("screenshot {file}"), outcome).then_some(path)
    }

    /// Regular files under this run's config, state and runtime directories
    /// that contain `needle` — for "terminal output is never written to disk"
    /// (D62, TS6 "terminal history").
    pub fn files_mentioning(&self, needle: &str) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![self.root.path().to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => pending.push(path),
                    // Sockets and links are skipped: only what was written.
                    Ok(kind) if kind.is_file() => {
                        let bytes = std::fs::read(&path).unwrap_or_default();
                        if bytes.windows(needle.len()).any(|window| window == needle.as_bytes()) {
                            found.push(path);
                        }
                    }
                    _ => {}
                }
            }
        }
        found
    }

    // ── the end ────────────────────────────────────────────────────────────

    /// Stops what the scenario started, keeps what is worth reading, prints
    /// the tally. Returns the number of failed steps.
    pub fn finish(mut self) -> usize {
        // Windows first: one that watches its daemon go may, by a bug, start
        // another — and that one would be left for the sweep to find.
        self.apps.clear();
        self.stop_daemon();
        self.keep_final_state();
        if self.root.kept() {
            let kept = self.root.path().display().to_string();
            self.journal.note(&format!("--keep: the run's directories stay in {kept}"));
        }
        let (scenario, shots, out) = (self.scenario.clone(), self.shots, self.out.clone());
        self.journal.summary(&scenario, shots, &out);
        self.journal.failed()
    }

    /// `molf stop` with this run's directories — only if a daemon answers
    /// there. A scenario that killed or stopped its daemon itself owes
    /// nothing; whatever survives this is swept with the root.
    fn stop_daemon(&mut self) {
        if self.daemon_pid().is_none() || !self.binary.is_file() {
            return;
        }
        let stopped = self.cli(&["stop"]);
        if stopped.code != Some(0) {
            self.journal.note("the daemon did not stop on request; it will be killed with the run's directories");
        }
        // `stop` is answered before the daemon is gone; give it a moment to
        // leave by itself, so that the sweep has nothing to report.
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.daemon_pid().is_some() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Config and state as the run left them, copied next to the screenshots:
    /// a failed assertion about `windows.json` is read there, after the
    /// temporary directories are gone.
    fn keep_final_state(&mut self) {
        for (name, from) in [("config", self.dirs.config.clone()), ("state", self.dirs.state.clone())] {
            let to = self.out.join("final").join(name);
            if let Err(error) = copy_tree(&from, &to) {
                self.journal.note(&format!("could not keep {name}: {error}"));
            }
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        // The way out of a panic, or of a scenario that returned early:
        // `finish` has already done this otherwise, and both are idempotent.
        self.apps.clear();
        self.stop_daemon();
    }
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_rows_are_the_lines_that_begin_with_an_ordinal() {
        let listed = "  1  shell                    Running        sh         /tmp\n\
                      \x20 2  build                    Exited (0)                /home/ada\n\
                      no daemon is running\n";
        let sessions = parse_sessions(listed);
        assert_eq!(sessions.iter().map(|session| session.ordinal).collect::<Vec<_>>(), [1, 2]);
        assert!(sessions[0].is_running());
        assert!(!sessions[1].is_running());
    }

    #[test]
    fn a_point_in_a_window_is_relative_to_where_the_window_is() {
        let window = Geometry { x: 120, y: 80, width: 1280, height: 800 };
        assert_eq!(window.at(0.5, 0.5), (760, 480));
        assert_eq!(window.at(0.0, 0.0), (120, 80));
    }
}
