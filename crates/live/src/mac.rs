//! Layer 3 on macOS (TS9): the built application on the real desktop of the
//! console user, driven over the daemon's protocol and observed through it,
//! its files and the WindowServer's list of windows.
//!
//! No synthetic input and no accessibility tree: both need permissions
//! (Accessibility, Screen Recording) that a process started from ssh or by
//! a runner does not have, and a test must not depend on a dialog the owner
//! clicked once. What a key does in the window is layer 2's on every
//! platform; what the daemon, the pty, the shell, the state files and the
//! tray do with it is checked here. A window is known to be up by the
//! WindowServer listing it on screen for the window's pid; the tray by the
//! menu bar's layer gaining a window while the helper lives (macOS 26 draws
//! third-party items in Control Center's name, so the item's own process
//! is not what to look for — `research/macos-tray`).
//!
//! Every test has its own root under `/tmp/molf-live-<pid>-<n>` with the
//! three directories, and its processes are found by that root in their
//! command line, the way `procs` does on Linux. Nothing here asks the kernel
//! for a death signal (there is none): `Drop` stops the daemon over the
//! protocol and kills what is left by the root.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use molf_client::{Client, Event};
use molf_layout::Workspace;
use molf_platform::Dirs;
use molf_proto::{Encoding, InputEvent, KeyAction, KeyInput, SessionId, SessionInfo};
use serde::Deserialize;

use crate::{POLL, SOON, STARTUP, nonce, observer::Observer, wait_until};

const ROOT_PREFIX: &str = "/tmp/molf-live-";

/// What a test may change about the start.
#[derive(Default, Clone)]
pub struct Options {
    /// Arguments after the directories, such as a folder.
    pub args: Vec<String>,
    /// Put in front of the window's `PATH`, and so of the daemon's and of
    /// every session's: the stand-in agents.
    pub path_prepend: Option<PathBuf>,
    /// More environment for the window and what it starts.
    pub env: Vec<(String, String)>,
    /// `settings.json` before the first start.
    pub settings: Option<String>,
    /// Environment naming a directory the fixture creates under the test's
    /// root, such as the stand-in agent's gates.
    pub dirs_in_root: Vec<(String, String)>,
    /// Whether the daemon starts the tray. Off unless a test is about it:
    /// the menu bar is one for every test running beside this one, and an
    /// item of theirs would be counted as ours.
    pub tray: bool,
}

/// `windows.json` as the window writes it: the layout's own type, so a change
/// of format fails here as a parse, not as a test that reads nothing.
#[derive(Deserialize)]
struct WindowsFile {
    #[allow(dead_code, reason = "read so that a file without it is refused")]
    version: u32,
    layout: Workspace,
}

pub struct App {
    pub dirs: Dirs,
    root: PathBuf,
    binary: PathBuf,
    options: Options,
    window: Option<Child>,
    /// Which start of the window this is: each has its own stderr file.
    starts: u32,
    /// How many more `molf` were spawned: each has its own stderr file too.
    spawned: Cell<u32>,
    observer: RefCell<Observer>,
    /// A client of its own for typing: an observer attach must not be the
    /// one that types, or the daemon would take its size (DM8).
    typist: RefCell<Option<Arc<Client>>>,
}

impl App {
    pub fn launch() -> App {
        Self::launch_with(Options::default())
    }

    /// Starts the window, waits for the daemon, the window on screen and
    /// one line typed and echoed through the whole chain.
    pub fn launch_with(options: Options) -> App {
        let mut app = Self::bare(options);
        app.start_window();
        app.wait_ready();
        app.round_trip();
        app
    }

    /// The directories and no `molf` yet: for a test that starts its
    /// processes itself.
    pub fn bare(options: Options) -> App {
        let binary = app_binary();
        sweep_stale_roots();
        let root = fresh_root();
        let dirs = Dirs::new(root.join("config"), root.join("state"), root.join("runtime"));
        for dir in [&dirs.config, &dirs.state] {
            std::fs::create_dir_all(dir).unwrap_or_else(|err| panic!("could not create {}: {err}", dir.display()));
        }
        // The person's login shell would bring their prompt and rc files into
        // every screen a test reads.
        std::fs::write(dirs.daemon_file(), daemon_json(options.tray)).expect("the config directory was just created");
        if let Some(settings) = &options.settings {
            std::fs::write(dirs.settings_file(), settings).expect("the config directory was just created");
        }
        App {
            observer: RefCell::new(Observer::new(dirs.clone())),
            dirs,
            root,
            binary,
            options,
            window: None,
            starts: 0,
            spawned: Cell::new(0),
            typist: RefCell::new(None),
        }
    }

    fn start_window(&mut self) {
        self.starts += 1;
        let stderr = std::fs::File::create(self.stderr_file(self.starts)).expect("the root is writable");
        let mut command = Command::new(&self.binary);
        command.args(self.dirs.as_args()).args(&self.options.args);
        self.apply(&mut command);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr);
        self.window = Some(procs::spawn("molf", &mut command));
    }

    fn stderr_file(&self, start: u32) -> PathBuf {
        self.root.join(format!("window-{start}.stderr"))
    }

    /// The environment every `molf` of this test runs with. What the test
    /// adds goes where a person's own goes, into the login shell's
    /// environment, which is the one the daemon gives its sessions (D208) —
    /// as on Linux (`app.rs`). Given to the window alone it would never
    /// reach a session, and a Mac with the real Claude Code on its `PATH`
    /// would run that one instead of the stand-in.
    fn apply(&self, command: &mut Command) {
        command.env("MOLF_LOG", "info");
        let mut exports: Vec<(String, String)> = self.options.env.clone();
        if let Some(dir) = &self.options.path_prepend {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let joined = std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&path)))
                .expect("PATH entries without a colon");
            command.env("PATH", joined);
            exports.push(("PATH".into(), format!("{}:$PATH", dir.display())));
        }
        command.envs(self.options.env.iter().map(|(k, v)| (k, v)));
        for (name, dir) in &self.options.dirs_in_root {
            let dir = self.root.join(dir);
            std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("could not create {}: {err}", dir.display()));
            command.env(name, &dir);
            exports.push((name.clone(), dir.display().to_string()));
        }
        if !exports.is_empty() {
            command.env("SHELL", crate::login_shell(&self.root, &exports));
        }
    }

    /// The window is up when the daemon answers, the WindowServer lists a
    /// window of the process, and the layout has been written with bounds.
    fn wait_ready(&mut self) {
        let pid = self.pid();
        wait_until("the daemon to answer", STARTUP, || {
            self.assert_window_runs();
            self.observer().answers().then_some(())
        });
        wait_until("a window of the application on screen", STARTUP, || {
            self.assert_window_runs();
            (!windows::of(pid).is_empty()).then_some(())
        });
        wait_until("the layout written with bounds", STARTUP, || {
            self.layout().filter(|l| l.windows().iter().all(|w| w.bounds.is_some()))
        });
    }

    /// One line through the whole chain — the daemon, the pty, the shell
    /// and back to an observer — before the test's first step.
    fn round_trip(&self) {
        let marker = format!("r-{}", nonce());
        wait_until("a session to type into", STARTUP, || self.sessions().filter(|s| !s.is_empty()));
        self.command(&format!("echo {marker}"));
        self.wait_output(&marker, STARTUP);
    }

    fn assert_window_runs(&self) {
        let stderr = std::fs::read_to_string(self.stderr_file(self.starts)).unwrap_or_default();
        let pid = self.pid();
        assert!(procs::alive(pid), "the window process {pid} ended during the start. Its stderr:\n{stderr}");
    }

    /// The directory everything of this test lives under.
    pub fn root(&self) -> &Path {
        &self.root
    }

    // ── The window process ──────────────────────────────────────────────

    pub fn pid(&self) -> u32 {
        self.window.as_ref().expect("a window process was started").id()
    }

    /// `kill -9` of the window process: what a crash of the window is.
    pub fn kill_window(&mut self) {
        if let Some(mut window) = self.window.take() {
            procs::kill(window.id());
            let _ = window.wait();
        }
    }

    /// Starts the window again with the same directories, as a person
    /// running `molf` after a crash would.
    pub fn relaunch(&mut self) {
        self.start_window();
        self.wait_ready();
    }

    /// Waits for the window process to end by itself.
    pub fn wait_window_exit(&mut self, within: Duration) -> ExitStatus {
        let window = self.window.as_mut().expect("a window process was started");
        let status = wait_until("the window process to exit", within, || window.try_wait().ok().flatten());
        self.window = None;
        status
    }

    /// Another `molf` with this test's directories and environment, run to
    /// its end: the second start of A1, or `--status` and `--stop`.
    pub fn run_molf(&self, args: &[&str]) -> Finished {
        let mut command = Command::new(&self.binary);
        command.args(self.dirs.as_args()).args(args);
        self.apply(&mut command);
        command.stdin(Stdio::null());
        let output = command.output().unwrap_or_else(|err| panic!("could not start molf {args:?}: {err}"));
        Finished {
            status: output.status,
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// Starts one more `molf` without waiting for it.
    pub fn spawn_molf(&self, args: &[&str]) -> Child {
        let mut command = Command::new(&self.binary);
        command.args(self.dirs.as_args()).args(args);
        self.apply(&mut command);
        let number = self.spawned.get() + 1;
        self.spawned.set(number);
        let stderr =
            std::fs::File::create(self.root.join(format!("more-{number}.stderr"))).expect("the root is writable");
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr);
        procs::spawn("molf (more)", &mut command)
    }

    /// The daemons serving this test's directories, found by the
    /// directories in their command line: they are nobody's children.
    pub fn daemons(&self) -> Vec<u32> {
        procs::with_cmdline(|line| line.contains("molf-server daemon") && procs::mentions(line, &self.root))
    }

    /// The workers under those daemons (D308).
    pub fn workers(&self) -> Vec<u32> {
        procs::with_cmdline(|line| line.contains("molf-server worker") && procs::mentions(line, &self.root))
    }

    /// The sessions' holders, by the runtime directory in their command line.
    pub fn holders(&self) -> Vec<u32> {
        procs::with_cmdline(|line| line.contains("molf-hold ") && procs::mentions(line, &self.root))
    }

    /// The tray's processes (TR2), found the same way.
    pub fn trays(&self) -> Vec<u32> {
        procs::with_cmdline(|line| line.contains("--tray") && procs::mentions(line, &self.root))
    }

    /// Every `molf` of this test that is neither the daemon nor the tray.
    /// The binary's path whole: `molf-hold` beside it starts with it too.
    pub fn windows_processes(&self) -> Vec<u32> {
        let binary = self.binary.to_string_lossy();
        procs::with_cmdline(|line| {
            procs::mentions(line, &self.root)
                && line.strip_prefix(binary.as_ref()).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
                && !line.contains("molf-server")
                && !line.contains("--tray")
        })
    }

    /// The daemon's log so far.
    pub fn daemon_log(&self) -> String {
        std::fs::read_to_string(self.dirs.daemon_log()).unwrap_or_default()
    }

    // ── What the daemon says ────────────────────────────────────────────

    pub fn observer(&self) -> std::cell::RefMut<'_, Observer> {
        self.observer.borrow_mut()
    }

    pub fn sessions(&self) -> Option<Vec<SessionInfo>> {
        self.observer().sessions()
    }

    pub fn screen(&self, session: SessionId) -> Option<String> {
        self.observer().screen(session)
    }

    /// Waits for a line that is exactly `line` on some session's screen and
    /// names the session.
    pub fn wait_output(&self, line: &str, within: Duration) -> SessionId {
        wait_until(&format!("the line {line:?} on a screen"), within, || {
            let sessions = self.sessions()?;
            sessions.into_iter().find_map(|session| {
                let screen = self.screen(session.id)?;
                screen.lines().any(|l| l.trim() == line).then_some(session.id)
            })
        })
    }

    /// Waits until `session`'s screen satisfies `test`, and hands it back.
    pub fn wait_screen(&self, session: SessionId, what: &str, test: impl Fn(&str) -> bool) -> String {
        wait_until(what, SOON, || self.screen(session).filter(|screen| test(screen)))
    }

    /// Types `line` and Enter into `session`, over the protocol — what the
    /// window sends when a key is pressed in it (T4), from a client of the
    /// test's own.
    pub fn type_line(&self, session: SessionId, line: &str) {
        let info = wait_until("the session to type into", SOON, || self.observer().session(session));
        let client = self.typist();
        client.input(info.id, info.incarnation, InputEvent::Text { text: line.to_string() });
        client.input(
            info.id,
            info.incarnation,
            InputEvent::Key(KeyInput { key: "enter".into(), mods: 0, text: None, action: KeyAction::Press }),
        );
    }

    /// A command line into the session in front of window 1.
    pub fn command(&self, line: &str) {
        self.type_line(self.front_session(), line);
    }

    fn typist(&self) -> Arc<Client> {
        if let Some(client) = self.typist.borrow().as_ref()
            && client.is_connected()
        {
            return client.clone();
        }
        let client = wait_until("a connection for typing", SOON, || {
            let (framed, hello) = molf_client::connect(
                &self.dirs.socket(),
                Encoding::MessagePack,
                molf_proto::ClientHello::window("molf-live-typist"),
            )
            .ok()?;
            Client::start(framed, hello, Box::new(|_: Event| {})).ok()
        });
        *self.typist.borrow_mut() = Some(client.clone());
        client
    }

    // ── What the window says ────────────────────────────────────────────

    /// The layout as last written to `windows.json`; `None` before the first
    /// write.
    pub fn layout(&self) -> Option<Workspace> {
        let text = std::fs::read_to_string(self.dirs.windows_state_file()).ok()?;
        let file: WindowsFile = serde_json::from_str(&text)
            .unwrap_or_else(|err| panic!("windows.json does not parse as the layout: {err}\n{text}"));
        Some(file.layout)
    }

    /// Waits until the written layout satisfies `test`.
    pub fn wait_layout(&self, what: &str, test: impl Fn(&Workspace) -> bool) -> Workspace {
        wait_until(what, SOON, || self.layout().filter(|layout| test(layout)))
    }

    /// When `windows.json` was last written.
    pub fn layout_written(&self) -> Option<SystemTime> {
        std::fs::metadata(self.dirs.windows_state_file()).and_then(|m| m.modified()).ok()
    }

    /// The layout as written after `since`: what a restarted window put back.
    pub fn layout_since(&self, since: Option<SystemTime>) -> Workspace {
        wait_until("windows.json written again", SOON, || {
            (self.layout_written() > since).then(|| self.layout()).flatten()
        })
    }

    /// The session whose tab has the keyboard, as the written layout says.
    pub fn front_session(&self) -> SessionId {
        let layout = self.wait_layout("a layout with a session in front", |l| l.front_session().is_some());
        SessionId(layout.front_session().expect("just checked").id)
    }

    // ── What the desktop says ───────────────────────────────────────────

    /// The windows of the window process the WindowServer shows on screen.
    pub fn windows_on_screen(&self) -> Vec<windows::OnScreen> {
        windows::of(self.pid())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(mut window) = self.window.take() {
            procs::kill(window.id());
            let _ = window.wait();
        }
        // The daemon leaves on request and takes the tray and the shells
        // with it; whatever stayed — a daemon that hung, a sleep in a pty
        // whose hangup was ignored — goes by the root.
        self.observer().shutdown();
        let deadline = Instant::now() + SOON;
        while !self.daemons().is_empty() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        procs::sweep(&self.root);
        // A failed test keeps its root: the stderr files and the daemon's
        // log are the evidence (TS4).
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

/// The daemon's configuration of every test: `/bin/sh`, and the tray only
/// where asked.
pub fn daemon_json(tray: bool) -> String {
    format!(r#"{{ "terminal": {{ "shell": "/bin/sh" }}, "tray": {tray} }}"#)
}

/// A `molf` run to its end.
pub struct Finished {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

impl Finished {
    pub fn success(&self) -> bool {
        self.status.success()
    }
}

/// The application to test: `MOLF_APP_BIN` (what `cargo xtask live` sets),
/// otherwise built once per test binary.
fn app_binary() -> PathBuf {
    static BUILT: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();
    if let Some(named) = std::env::var_os("MOLF_APP_BIN").map(PathBuf::from) {
        return named;
    }
    BUILT
        .get_or_init(|| {
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let built = Command::new(cargo)
                .current_dir(&workspace)
                .args(["build", "-p", "molf", "-p", "molf-server"])
                .status()
                .map_err(|err| format!("cargo did not run: {err}"))?;
            if !built.success() {
                return Err(format!("`cargo build -p molf -p molf-server` failed: {built}"));
            }
            let target = match std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
                Some(dir) if dir.is_relative() => workspace.join(dir),
                Some(dir) => dir,
                None => workspace.join("target"),
            };
            Ok(target.join("debug").join("molf"))
        })
        .clone()
        .unwrap_or_else(|err| panic!("no application to test: {err}"))
}

fn fresh_root() -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let root = PathBuf::from(format!("{ROOT_PREFIX}{}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
    procs::sweep(&root);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap_or_else(|err| panic!("could not create {}: {err}", root.display()));
    root
}

/// Roots of runs that died without their `Drop`: swept and removed, but only
/// those of test processes that are gone.
fn sweep_stale_roots() {
    let Ok(entries) = std::fs::read_dir("/tmp") else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(rest) = path.to_str().and_then(|p| p.strip_prefix(ROOT_PREFIX)) else { continue };
        let Some(pid) = rest.split('-').next().and_then(|pid| pid.parse::<u32>().ok()) else { continue };
        if pid != std::process::id() && !procs::alive(pid) {
            procs::sweep(&path);
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Processes, the BSD way: `ps` for the table, `kill` and `getsid` for the
/// rest. No `/proc` and no death signal here.
pub mod procs {
    use std::{
        os::unix::process::CommandExt,
        path::Path,
        process::{Child, Command},
    };

    /// A child that leads its own process group, so a kill takes what it
    /// started along.
    pub fn spawn(label: &str, command: &mut Command) -> Child {
        command.process_group(0);
        command.spawn().unwrap_or_else(|err| panic!("could not start {label} ({:?}): {err}", command.get_program()))
    }

    /// `(pid, ppid, command line)` of every process of this user.
    pub fn table() -> Vec<(u32, u32, String)> {
        let Ok(output) = Command::new("ps").args(["-axo", "pid=,ppid=,command="]).output() else { return Vec::new() };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                // Both numbers are right-aligned, so each is followed by any
                // number of spaces; the command is everything after them.
                let (pid, rest) = line.trim_start().split_once(' ')?;
                let (ppid, command) = rest.trim_start().split_once(' ')?;
                Some((pid.parse().ok()?, ppid.parse().ok()?, command.trim_start().to_string()))
            })
            .collect()
    }

    /// The pids whose command line satisfies `wanted`, this process aside.
    pub fn with_cmdline(wanted: impl Fn(&str) -> bool) -> Vec<u32> {
        let own = std::process::id();
        table().into_iter().filter(|(pid, _, line)| *pid != own && wanted(line)).map(|(pid, _, _)| pid).collect()
    }

    /// Whether a command line names a path under `root`.
    pub fn mentions(line: &str, root: &Path) -> bool {
        line.contains(root.to_string_lossy().as_ref())
    }

    /// The processes below `pid`, however deep: a session's shell and what
    /// it runs are the daemon's descendants.
    pub fn descendants(pid: u32) -> Vec<(u32, String)> {
        let table = table();
        let mut found = Vec::new();
        let mut parents = vec![pid];
        while let Some(parent) = parents.pop() {
            for (child, ppid, line) in &table {
                if *ppid == parent && !found.iter().any(|(pid, _)| pid == child) {
                    found.push((*child, line.clone()));
                    parents.push(*child);
                }
            }
        }
        found
    }

    /// Kills every process whose command line names `root`, and reports
    /// how many there were.
    pub fn sweep(root: &Path) -> usize {
        let found = with_cmdline(|line| mentions(line, root));
        for pid in &found {
            kill(*pid);
        }
        found.len()
    }

    pub fn kill(pid: u32) {
        // SAFETY: plain syscall on a pid from the process table.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }

    /// Alive and not a zombie: `kill 0` says a zombie is there, `ps` says
    /// what state it is in.
    pub fn alive(pid: u32) -> bool {
        let Ok(output) = Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output() else {
            return false;
        };
        let state = String::from_utf8_lossy(&output.stdout);
        !state.trim().is_empty() && !state.trim().starts_with('Z')
    }

    /// The session id of a process (`setsid` makes a daemon the leader of one).
    pub fn session_of(pid: u32) -> Option<u32> {
        // SAFETY: plain syscall; a pid that is gone is ESRCH.
        let sid = unsafe { libc::getsid(pid as i32) };
        (sid > 0).then_some(sid as u32)
    }

    pub fn parent_of(pid: u32) -> Option<u32> {
        table().into_iter().find(|(p, _, _)| *p == pid).map(|(_, ppid, _)| ppid)
    }
}

/// The WindowServer's list of what is on screen, which needs no permission
/// for owners, layers and bounds (names do). The menu bar's own layer is 25.
pub mod windows {
    use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFNumberType, CFString};
    use objc2_core_graphics::{
        CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowLayer, kCGWindowNumber,
        kCGWindowOwnerPID,
    };

    pub const MENU_BAR_LAYER: i64 = 25;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct OnScreen {
        pub owner: u32,
        pub number: i64,
        pub layer: i64,
    }

    /// Everything on screen right now.
    pub fn all() -> Vec<OnScreen> {
        let Some(list) = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID) else {
            return Vec::new();
        };
        let list: &CFArray = &list;
        (0..list.count())
            .filter_map(|index| {
                // SAFETY: the index is within the count; the list holds
                // dictionaries, as the function documents.
                let dict = unsafe { &*list.value_at_index(index).cast::<CFDictionary>() };
                // SAFETY: the keys are the framework's own statics.
                let (owner, layer, number) = unsafe {
                    (number(dict, kCGWindowOwnerPID)?, number(dict, kCGWindowLayer)?, number(dict, kCGWindowNumber)?)
                };
                Some(OnScreen { owner: owner as u32, number, layer })
            })
            .collect()
    }

    /// The on-screen windows of one process.
    pub fn of(pid: u32) -> Vec<OnScreen> {
        all().into_iter().filter(|w| w.owner == pid).collect()
    }

    /// How many windows the menu bar's layer has: an item of the bar is one.
    pub fn menu_bar_items() -> usize {
        all().into_iter().filter(|w| w.layer == MENU_BAR_LAYER).count()
    }

    fn number(dict: &CFDictionary, key: &CFString) -> Option<i64> {
        // SAFETY: a CFString key into a dictionary of CF values; the value,
        // when there, is a CFNumber for these keys.
        let value = unsafe { dict.value((key as *const CFString).cast()) };
        if value.is_null() {
            return None;
        }
        let number = unsafe { &*value.cast::<CFNumber>() };
        let mut out: i64 = 0;
        unsafe { number.value(CFNumberType::SInt64Type, (&mut out as *mut i64).cast()) }.then_some(out)
    }
}
