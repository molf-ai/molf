//! Live tests against the running application (TS2): the fixture and the
//! helpers. The tests themselves are in `tests/`.
//!
//! Each test gets **its own application** — own window, own daemon, own
//! directories. The fixture starts the built binary, waits until the platform
//! sees its window, and kills everything when the test ends. That is why no
//! test has to reset anything: a fresh window costs a third of a second and is
//! cheaper to reason about than shared state.
//!
//! Run with `cargo xtask live`, which provides the display and the
//! accessibility bus these tests need. They are not `#[ignore]`: the crate is
//! outside `default-members`, so an ordinary `cargo test` never builds it, and
//! `#[ignore]` keeps its own meaning — a test that is temporarily broken.

use std::{
    ops::Deref,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

pub use xa11y::{App, Element};
use xa11y::AppExt;

/// Roles as xa11y reports them, which is **not** how the window declares them.
///
/// xa11y folds the vocabularies of AT-SPI, AXUIElement and UI Automation into
/// one. A selector written in AccessKit's words does not fail — it matches
/// nothing, silently, and the test times out. Every mapping below was read off
/// a tree dump (`research/ui-automation/log.md`); check a new one the same
/// way (`AppUnderTest::dump`), never by guessing.
pub mod role {
    /// GPUI's root node of a window; its name is the window's title.
    pub const WINDOW: &str = "window";
    /// `Role::Terminal`. AT-SPI has a `terminal` role and xa11y reads it as a
    /// text area, then narrows a text area without the MULTI_LINE state to a
    /// text field. A terminal that starts to declare itself multi-line will
    /// show up as `text_area` — the dump in the failure says so.
    pub const TERMINAL: &str = "text_field";
    /// `Role::Pane`.
    pub const PANE: &str = "group";
    /// `Role::Splitter`.
    pub const SPLITTER: &str = "separator";
    /// `Role::TabList`.
    pub const TAB_LIST: &str = "tab_group";
    pub const TAB: &str = "tab";
    pub const BUTTON: &str = "button";
    pub const TOOLBAR: &str = "toolbar";
    /// `Role::Label`.
    pub const LABEL: &str = "static_text";
    /// `Role::Status`.
    pub const STATUS: &str = "status";
}

/// `button[name='Split right']` — a role and the label `control(role, label)`
/// gave the element (TS5).
pub fn named(role: &str, label: &str) -> String {
    // The selector grammar takes either quote and has no escape.
    let quote = if label.contains('\'') { '"' } else { '\'' };
    format!("{role}[name={quote}{label}{quote}]")
}

/// How long the window gets to register and draw its first frame. A debug
/// build starting a daemon on a loaded machine, not a typical case.
const STARTUP: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(25);

/// The three directories of A9, this test's own.
pub struct Dirs {
    pub config: PathBuf,
    pub state: PathBuf,
    pub runtime: PathBuf,
}

impl Dirs {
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

/// An application of our own, gone when the test is.
pub struct AppUnderTest {
    app: App,
    process: Child,
    binary: PathBuf,
    /// Parent of the three directories; what the final sweep looks for.
    root: PathBuf,
    dirs: Dirs,
}

impl AppUnderTest {
    /// Starts the application with `args` and this test's own directories.
    pub fn launch(args: &[&str]) -> Self {
        Self::launch_with(args, &[])
    }

    /// The same, with extra environment for the application.
    pub fn launch_with(args: &[&str], environment: &[(&str, &str)]) -> Self {
        preflight();

        // `CARGO_BIN_EXE_*` only exists for binaries of the *same* package, so
        // the path comes from the runner, with a guess for a direct run.
        let binary = std::env::var_os("MOLF_APP_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/molf"));

        let root = fresh_root();
        let dirs = Dirs { config: root.join("config"), state: root.join("state"), runtime: root.join("runtime") };
        for dir in [&dirs.config, &dirs.state, &dirs.runtime] {
            std::fs::create_dir_all(dir).unwrap_or_else(|err| panic!("could not create {}: {err}", dir.display()));
        }
        // The login shell would bring the person's prompt and rc files into
        // the tree the tests read.
        std::fs::write(dirs.config.join("daemon.json"), r#"{ "terminal": { "shell": "/bin/sh" } }"#)
            .expect("the config directory was just created");

        let process = Command::new(&binary)
            .args(args)
            .args(dirs.as_args())
            .envs(environment.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|err| panic!("could not start {}: {err} — `cargo xtask live` builds it", binary.display()));

        // From here on a panic must still clean up, so the guard exists before
        // the first thing that can fail.
        let mut starting = Starting { process: Some(process), binary: binary.clone(), root: root.clone(), dirs: Some(dirs) };
        let pid = starting.process.as_ref().expect("just set").id();

        // By process id, not by name: a window from the previous test may
        // still be shutting down, and by name we would attach to a corpse.
        let app = App::by_pid(pid, STARTUP).unwrap_or_else(|err| panic!("the window never registered: {err}"));

        let fixture = Self {
            app,
            process: starting.process.take().expect("still ours"),
            binary,
            root,
            dirs: starting.dirs.take().expect("still ours"),
        };
        // Registering and being drawn are different moments: the process
        // appears on the bus before its first frame fills the tree. Every test
        // starts from a window that has actually rendered.
        wait_for(&fixture, role::WINDOW, STARTUP);
        fixture
    }

    pub fn pid(&self) -> u32 {
        self.process.id()
    }

    pub fn dirs(&self) -> &Dirs {
        &self.dirs
    }

    /// The CLI role against this test's daemon: `(exit code, stdout)`. `None`
    /// for the code when it did not answer in time.
    pub fn cli(&self, args: &[&str]) -> (Option<i32>, String) {
        cli(&self.binary, &self.dirs, args, Duration::from_secs(15))
    }

    /// The whole accessibility tree, the way a failure prints it.
    pub fn dump(&self) -> String {
        dump(&self.app)
    }
}

impl Deref for AppUnderTest {
    type Target = App;

    fn deref(&self) -> &App {
        &self.app
    }
}

impl Drop for AppUnderTest {
    fn drop(&mut self) {
        if thread::panicking() {
            keep_evidence(&self.app);
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
        stop_everything(&self.binary, &self.dirs, &self.root);
    }
}

/// The application between `spawn` and a finished fixture: if the window never
/// registers, the panic that reports it must not leave the process and its
/// daemon behind.
struct Starting {
    process: Option<Child>,
    binary: PathBuf,
    root: PathBuf,
    dirs: Option<Dirs>,
}

impl Drop for Starting {
    fn drop(&mut self) {
        let (Some(mut process), Some(dirs)) = (self.process.take(), self.dirs.take()) else { return };
        let _ = process.kill();
        let _ = process.wait();
        stop_everything(&self.binary, &dirs, &self.root);
    }
}

/// A missing environment should say so in one line, not time out on D-Bus
/// somewhere deep inside the driver.
fn preflight() {
    assert!(
        cfg!(target_os = "linux"),
        "live tests are unsupported on this platform: they need an accessibility harness that exists for Linux only \
         (TS3)"
    );
    assert!(
        std::env::var_os("MOLF_A11Y_READY").is_some(),
        "live tests need the accessibility environment — run `cargo xtask live`"
    );
}

/// `/tmp` and short on purpose: the runtime directory holds the daemon's
/// socket, and a unix socket path is capped near 108 bytes (A9).
fn fresh_root() -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let base = std::env::var_os("MOLF_LIVE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/tmp/molf-l-{}", std::process::id())));
    // The pid is in the name even under the runner's root: test binaries of
    // one run share that root, and each counts from zero.
    let root = base.join(format!("{}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn cli(binary: &Path, dirs: &Dirs, args: &[&str], within: Duration) -> (Option<i32>, String) {
    // Through a file: a pipe stays open for as long as anything the CLI
    // started holds it, and the deadline would mean nothing.
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let capture = dirs.state.join(format!("cli-{}.out", SERIAL.fetch_add(1, Ordering::Relaxed)));
    let Ok(file) = std::fs::File::create(&capture) else { return (None, String::new()) };
    let spawned =
        Command::new(binary).args(args).args(dirs.as_args()).stdin(Stdio::null()).stdout(file).stderr(Stdio::null()).spawn();
    let Ok(mut child) = spawned else { return (None, String::new()) };
    let deadline = Instant::now() + within;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let stdout = std::fs::read_to_string(&capture).unwrap_or_default();
    let _ = std::fs::remove_file(&capture);
    (code, stdout)
}

/// The daemon the application started is nobody's child — it detaches on
/// purpose — so it is asked to stop, and then whatever still runs out of this
/// test's directories is killed by its command line.
fn stop_everything(binary: &Path, dirs: &Dirs, root: &Path) {
    if dirs.runtime.join("daemon.sock").exists() {
        let _ = cli(binary, dirs, &["stop"], Duration::from_secs(5));
    }
    let root_text = root.to_string_lossy();
    let inside = |arg: &str| {
        let value = arg.split_once('=').map_or(arg, |(_, value)| value);
        value.strip_prefix(root_text.as_ref()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let own = std::process::id();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else { continue };
        let Ok(command_line) = std::fs::read(entry.path().join("cmdline")) else { continue };
        let mentions = command_line.split(|byte| *byte == 0).any(|arg| inside(&String::from_utf8_lossy(arg)));
        if pid != own && mentions {
            // SAFETY: plain syscall on a pid just read from /proc.
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        }
    }
    let _ = std::fs::remove_dir_all(root);
}

/// What a failed test leaves for whoever reads the failure: the tree as text
/// and the display as a picture, in `MOLF_LIVE_OUT` (TS acceptance 2).
fn keep_evidence(app: &App) {
    let Some(out) = std::env::var_os("MOLF_LIVE_OUT").map(PathBuf::from) else { return };
    let test = thread::current().name().unwrap_or("test").replace("::", "-");
    let tree = out.join(format!("{test}.tree.txt"));
    if std::fs::write(&tree, dump(app)).is_ok() {
        eprintln!("the accessibility tree at the failure: {}", tree.display());
    }
    let picture = out.join(format!("{test}.png"));
    let taken = Command::new("import").args(["-window", "root"]).arg(&picture).stderr(Stdio::null()).status();
    if taken.is_ok_and(|status| status.success()) {
        eprintln!("the display at the failure: {}", picture.display());
    }
}

pub fn dump(app: &App) -> String {
    app.dump(None).unwrap_or_else(|err| format!("(the tree could not be read: {err})"))
}

/// Every element the selector matches right now. No waiting.
pub fn all(app: &App, selector: &str) -> Vec<Element> {
    app.locator(selector).elements().unwrap_or_else(|err| panic!("selector {selector:?} failed: {err}"))
}

/// Waits until the selector matches at least once and hands back what
/// matched. xa11y waits by itself when *acting* on an element, but reading is
/// immediate — and what a process prints arrives when it arrives.
pub fn wait_for(app: &App, selector: &str, within: Duration) -> Vec<Element> {
    let started = Instant::now();
    loop {
        let found = app.locator(selector).elements().unwrap_or_default();
        if !found.is_empty() {
            return found;
        }
        assert!(started.elapsed() < within, "nothing matched {selector:?} within {within:?}. The tree:\n{}", dump(app));
        thread::sleep(POLL);
    }
}

/// Exactly one element for the selector — anything else is a test bug or a
/// regression, and both should say so at once, with the tree.
pub fn one(app: &App, selector: &str) -> Element {
    let found = wait_for(app, selector, Duration::from_secs(5));
    assert_eq!(found.len(), 1, "selector {selector:?} matched {} elements. The tree:\n{}", found.len(), dump(app));
    found.into_iter().next().expect("one element")
}

pub fn names(elements: &[Element]) -> Vec<String> {
    elements.iter().filter_map(|element| element.data().name.clone()).collect()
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
