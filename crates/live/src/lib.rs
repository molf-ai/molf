//! Layer 3 (TS3): the built application, driven and observed from outside.
//!
//! Each test starts **its own world**: a display, a session bus with an
//! accessibility stack and a stand-in notification server ([`env`]), its own
//! directories, and the `molf` binary in them ([`app::App`]). Nothing is
//! shared between tests, so they run side by side and none has to reset
//! anything. Everything a test started dies with it: in `Drop`, and — when
//! no `Drop` runs — by the kernel's death signal ([`procs`]).
//!
//! What a test asserts on is read the way the product exposes it: the
//! accessibility tree (names, roles, the terminal's text), `windows.json`
//! through the layout's own types, and the daemon over its protocol
//! ([`observer`]). A screenshot is evidence, never an assertion.
//!
//! Run with `cargo xtask live`, which builds the application first; run any
//! other way (`cargo test --workspace`), the fixture builds it itself. The tests
//! are not `#[ignore]`: the crate stays out of `default-members`, so the quick
//! loop never builds them, and `#[ignore]` keeps its meaning — a test that is
//! temporarily broken.
//!
//! On macOS ([`mac`], TS9) the application runs on the real desktop of the
//! console user, is driven over the daemon's protocol and observed through
//! it, its files and the WindowServer's list of windows: synthetic input and
//! the accessibility tree need permissions a process from ssh or a runner
//! does not have. The scenarios are `tests/live/macos.rs`.
//!
//! On Windows ([`win`], spec/windows.md slice 3) the application runs on the
//! desktop of the stand's logged-on user, reached through the stand's
//! bridge; it is driven over the protocol and, where a key is the point,
//! with `SendInput`, and observed through the protocol, its files and UI
//! Automation. The scenarios are `tests/live/windows.rs`.

#[cfg(target_os = "linux")]
pub mod app;
#[cfg(target_os = "linux")]
pub mod env;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod observer;
#[cfg(target_os = "linux")]
pub mod procs;
#[cfg(target_os = "linux")]
pub mod ssh;
#[cfg(windows)]
pub mod win;
#[cfg(target_os = "linux")]
pub mod x;

use std::{
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
pub use xa11y::{Element, Rect};

/// How often a wait looks again.
pub const POLL: Duration = Duration::from_millis(25);

/// The window's first frame on a loaded machine with a debug build and a
/// daemon to start.
pub const STARTUP: Duration = Duration::from_secs(20);

/// Everything after the start: a keystroke's echo, a layout write, an agent's report.
pub const SOON: Duration = Duration::from_secs(8);

/// Polls `probe` until it has an answer, or panics with `what` after
/// `within`. The only way a test waits: no sleeps, and every wait has a
/// deadline and says what it waited for.
pub fn wait_until<T>(what: &str, within: Duration, probe: impl FnMut() -> Option<T>) -> T {
    poll(within, probe).unwrap_or_else(|| panic!("waited {within:?} for {what}"))
}

/// The same, with the deadline an answer rather than a failure: for the
/// rare step that is retried.
pub fn poll<T>(within: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let started = Instant::now();
    loop {
        if let Some(found) = probe() {
            return Some(found);
        }
        if started.elapsed() >= within {
            return None;
        }
        thread::sleep(POLL);
    }
}

/// Holds `condition` for `during` and panics as soon as it fails: for "must
/// not come back" rather than "must arrive".
pub fn holds(what: &str, during: Duration, mut condition: impl FnMut() -> bool) {
    let started = Instant::now();
    while started.elapsed() < during {
        assert!(condition(), "{what} stopped holding after {:?}", started.elapsed());
        thread::sleep(POLL);
    }
}

/// A token no earlier output can contain by accident.
pub fn nonce() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let nanos =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    format!("{:x}{:x}", nanos, SERIAL.fetch_add(1, Ordering::Relaxed))
}

/// Roles as xa11y reports them, which is **not** how the window declares
/// them. xa11y folds the vocabularies of AT-SPI, AXUIElement and UI
/// Automation into one, and a selector written in AccessKit's words matches
/// nothing, silently. Every entry here was read off a tree dump of this GPUI
/// pin under Xvfb (see `App::dump`); check a new one the same way.
pub mod role {
    /// GPUI's root node of a window; its name is the window's title.
    pub const WINDOW: &str = "window";
    /// `Role::Terminal`. AT-SPI reads it as a text area and narrows one
    /// without the multi-line state to a text field.
    #[cfg(not(windows))]
    pub const TERMINAL: &str = "text_field";
    /// `Role::Terminal` on Windows: AccessKit gives UIA a Document control
    /// (`accesskit_windows` `node.rs`), which xa11y names a web area. Read
    /// in the sources, not yet off a dump of the stand.
    #[cfg(windows)]
    pub const TERMINAL: &str = "web_area";
    /// `Role::Image`: the viewer of a picture opened from a terminal.
    pub const IMAGE: &str = "image";
    pub const TAB: &str = "tab";
    pub const BUTTON: &str = "button";
    /// `Role::ListItem`: a row of the session list.
    pub const LIST_ITEM: &str = "list_item";
    /// `Role::Label`: AT-SPI's label, xa11y's static text.
    pub const LABEL: &str = "static_text";
    /// An item of a native menu: the Windows tray's.
    pub const MENU_ITEM: &str = "menu_item";
    /// `Role::RadioButton`: one of the settings' segmented choices.
    pub const RADIO: &str = "radio_button";
}

/// `button[name='Split right']`: a role and the label `control(role, label)`
/// gave the element (TS7).
pub fn named(role: &str, label: &str) -> String {
    // The selector grammar takes either quote and has no escape.
    let quote = if label.contains('\'') { '"' } else { '\'' };
    format!("{role}[name={quote}{label}{quote}]")
}

/// The middle of an element on the screen, where a click lands.
#[cfg(target_os = "linux")]
pub fn centre(bounds: Rect) -> (i32, i32) {
    (bounds.x + bounds.width as i32 / 2, bounds.y + bounds.height as i32 / 2)
}

/// A login shell for a test (D208): the person's own, with `exports` added
/// after their profile, written under `root` and named by `SHELL`. The
/// daemon asks `$SHELL -l -i -c COMMAND` for its environment; this puts the
/// exports in front of the command, so they win over whatever the profile
/// set. A value may name `$PATH`, which the profile has set by then.
#[cfg(unix)]
pub fn login_shell(root: &std::path::Path, exports: &[(String, String)]) -> std::path::PathBuf {
    let real = std::env::var("SHELL").ok().filter(|s| s.starts_with('/')).unwrap_or_else(|| "/bin/sh".into());
    let prefix: String =
        exports.iter().map(|(name, value)| format!("export {name}=\"{}\"; ", value.replace('"', "\\\""))).collect();
    let script = format!(
        "#!/bin/sh\n\
         # The login shell of a live test: {real}, the test's environment after its profile.\n\
         n=$#; i=0\n\
         for arg do\n\
         \x20 shift; i=$((i + 1))\n\
         \x20 if [ \"$i\" -eq \"$n\" ]; then set -- \"$@\" '{prefix_quoted}'\"$arg\"; else set -- \"$@\" \"$arg\"; fi\n\
         done\n\
         exec {real} \"$@\"\n",
        prefix_quoted = prefix.replace('\'', r"'\''"),
    );
    std::fs::create_dir_all(root).expect("the root is writable");
    let path = root.join("login-shell");
    std::fs::write(&path, script).expect("the root is writable");
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(&path, permissions).unwrap();
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_with_an_apostrophe_still_makes_a_selector() {
        assert_eq!(named(role::BUTTON, "Split right"), "button[name='Split right']");
        assert_eq!(named(role::TAB, "ada's shell"), "tab[name=\"ada's shell\"]");
    }
}
