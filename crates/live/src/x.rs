//! The display, as `xdotool` reaches it: windows, keys, the mouse.
//!
//! Two lessons from the archive's live runs are built in. There is no window
//! manager under Xvfb, so nothing gives a window the keyboard on its own:
//! every input first focuses its window. And a chord typed at xdotool's
//! default speed arrives with its modifiers already released — GPUI then sees
//! a bare letter — so keys go with a delay of 120 ms.

use std::{process::Command, time::Duration};

use crate::procs::{self, Finished};

/// A window of the display, as xdotool numbers it.
pub type Win = u64;

/// Past this a helper against a live display has hung, not worked slowly.
const HELPER: Duration = Duration::from_secs(10);

pub struct X {
    display: String,
}

impl X {
    pub fn new(display: &str) -> Self {
        Self { display: display.to_string() }
    }

    pub fn display(&self) -> &str {
        &self.display
    }

    fn run(&self, program: &str, args: &[&str]) -> Finished {
        let finished = procs::run(
            program,
            Command::new(program).args(args).env("DISPLAY", &self.display).env_remove("WAYLAND_DISPLAY"),
            HELPER,
        );
        assert!(finished.status.is_some(), "{program} {args:?} hung for {HELPER:?}");
        finished
    }

    fn xdotool(&self, args: &[&str]) -> Finished {
        self.run("xdotool", args)
    }

    /// The mapped windows of a process. Polled by the caller, never
    /// `search --sync`: that waits without a deadline of its own.
    pub fn windows_of(&self, pid: u32) -> Vec<Win> {
        let found = self.xdotool(&["search", "--onlyvisible", "--pid", &pid.to_string()]);
        found.stdout.lines().filter_map(|line| line.trim().parse().ok()).collect()
    }

    /// The mapped windows titled `name`, whoever's they are.
    pub fn windows_named(&self, name: &str) -> Vec<Win> {
        let found = self.xdotool(&["search", "--onlyvisible", "--name", name]);
        found.stdout.lines().filter_map(|line| line.trim().parse().ok()).collect()
    }

    pub fn name(&self, win: Win) -> String {
        self.xdotool(&["getwindowname", &win.to_string()]).stdout.trim().to_string()
    }

    /// `(x, y, width, height)` on the screen.
    pub fn geometry(&self, win: Win) -> Option<(i32, i32, u32, u32)> {
        let out = self.xdotool(&["getwindowgeometry", "--shell", &win.to_string()]).stdout;
        let field = |name: &str| {
            out.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('=')?.trim().parse::<i64>().ok())
        };
        Some((field("X")? as i32, field("Y")? as i32, field("WIDTH")? as u32, field("HEIGHT")? as u32))
    }

    pub fn resize(&self, win: Win, width: u32, height: u32) {
        let done = self.xdotool(&["windowsize", &win.to_string(), &width.to_string(), &height.to_string()]);
        assert!(done.success(), "xdotool windowsize failed: {}", done.stderr);
    }

    pub fn focus(&self, win: Win) {
        let done = self.xdotool(&["windowfocus", &win.to_string()]);
        assert!(done.success(), "xdotool windowfocus {win} failed: {}", done.stderr);
    }

    /// A chord in xdotool's spelling (`ctrl+shift+d`), into `win`.
    pub fn key(&self, win: Win, chord: &str) {
        self.focus(win);
        let done = self.xdotool(&["key", "--clearmodifiers", "--delay", "120", chord]);
        assert!(done.success(), "xdotool key {chord} failed: {}", done.stderr);
    }

    /// Text as typed, without Return.
    pub fn type_text(&self, win: Win, text: &str) {
        self.focus(win);
        let done = self.xdotool(&["type", "--delay", "15", "--", text]);
        assert!(done.success(), "xdotool type failed: {}", done.stderr);
    }

    /// A shell command line: the text and Return.
    pub fn command(&self, win: Win, line: &str) {
        self.type_text(win, line);
        self.key(win, "Return");
    }

    /// A key held, in xdotool's spelling (`ctrl`), until [`X::key_up`]: a
    /// modifier for a click.
    pub fn key_down(&self, key: &str) {
        self.xdotool(&["keydown", key]);
    }

    pub fn key_up(&self, key: &str) {
        self.xdotool(&["keyup", key]);
    }

    pub fn move_to(&self, x: i32, y: i32) {
        self.xdotool(&["mousemove", &x.to_string(), &y.to_string()]);
    }

    pub fn button_down(&self, button: u8) {
        self.xdotool(&["mousedown", &button.to_string()]);
    }

    pub fn button_up(&self, button: u8) {
        self.xdotool(&["mouseup", &button.to_string()]);
    }

    /// `count` clicks in a row at the pointer, close enough for a double
    /// click.
    pub fn click(&self, button: u8, count: u32) {
        self.xdotool(&["click", "--repeat", &count.to_string(), "--delay", "60", &button.to_string()]);
    }

    /// One of the X selections as text: `clipboard` or `primary`.
    pub fn selection(&self, which: &str) -> String {
        self.run("xclip", &["-o", "-selection", which]).stdout
    }

    /// Owns `which` with `text`; `xclip` stays behind to serve it.
    pub fn set_selection(&self, which: &str, text: &str) {
        // Tests side by side share this process and the temporary directory.
        static SERIAL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let file = std::env::temp_dir().join(format!("molf-live-selection-{}-{serial}", std::process::id()));
        std::fs::write(&file, text).expect("the temporary directory is writable");
        let done = self.run("xclip", &["-i", "-selection", which, &file.to_string_lossy()]);
        let _ = std::fs::remove_file(&file);
        assert!(done.success(), "xclip -i failed: {}", done.stderr);
    }

    /// The whole display as a picture, for evidence.
    pub fn screenshot(&self, to: &std::path::Path) -> bool {
        self.run("import", &["-display", &self.display, "-window", "root", &to.to_string_lossy()]).success()
    }
}
