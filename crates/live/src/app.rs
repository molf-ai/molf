//! One application under test: its environment, its directories, its window
//! process, and whatever that process started.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::Arc,
    thread,
    time::{Duration, SystemTime},
};

use molf_layout::Workspace;
use molf_platform::Dirs;
use molf_proto::{SessionId, SessionInfo};
use serde::Deserialize;
use xa11y::Element;

use crate::{
    SOON, STARTUP,
    env::{Env, Notification},
    nonce,
    observer::Observer,
    procs::{self, Finished, Proc},
    role, wait_until,
    x::{Win, X},
};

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
    /// `settings.json` before the first start: what the window reads on the
    /// way up rather than as a change.
    pub settings: Option<String>,
    /// `daemon.json` before the first start, instead of the default one.
    pub daemon_json: Option<String>,
    /// Environment naming a directory the fixture creates under the test's
    /// root, such as the stand-in agent's gates: the root does not exist
    /// before the launch, and a directory elsewhere would outlive the test.
    pub dirs_in_root: Vec<(String, String)>,
    /// The window's own working directory, as a launcher would leave it;
    /// the test's when `None`.
    pub cwd: Option<PathBuf>,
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
    pub x: X,
    pub dirs: Dirs,
    root: PathBuf,
    binary: PathBuf,
    options: Options,
    window: Option<Proc>,
    /// Which start of the window this is: each has its own stderr file.
    starts: u32,
    /// How many more `molf` were spawned: each has its own stderr file too.
    spawned: std::cell::Cell<u32>,
    a11y: Option<xa11y::App>,
    provider: Arc<dyn xa11y::Provider>,
    observer: RefCell<Observer>,
    /// Last: the display and the buses outlive everything that used them.
    pub env: Env,
}

impl App {
    pub fn launch() -> App {
        Self::launch_with(Options::default())
    }

    /// Starts the window, waits for its first frame and for one keystroke's
    /// round trip.
    pub fn launch_with(options: Options) -> App {
        let mut app = Self::bare(options);
        app.start_window();
        app.wait_ready();
        app.round_trip();
        app
    }

    /// The environment and the directories, and no `molf` yet: for a test
    /// that starts its processes itself.
    pub fn bare(options: Options) -> App {
        let binary = app_binary();
        sweep_stale_roots();

        let env = Env::start();
        let root = fresh_root();
        let dirs = Dirs::new(root.join("config"), root.join("state"), root.join("runtime"));
        for dir in [&dirs.config, &dirs.state] {
            std::fs::create_dir_all(dir).unwrap_or_else(|err| panic!("could not create {}: {err}", dir.display()));
        }
        // The person's login shell would bring their prompt and rc files into
        // every screen a test reads. No output history unless a test asks:
        // a test's screens then hold only what the test itself wrote.
        let daemon_json = options.daemon_json.clone().unwrap_or_else(|| {
            r#"{ "terminal": { "shell": "/bin/sh" }, "voice": { "enabled": true }, "sessions": { "keep_output": false } }"#
                .to_string()
        });
        std::fs::write(dirs.daemon_file(), daemon_json).expect("the config directory was just created");
        if let Some(settings) = &options.settings {
            std::fs::write(dirs.settings_file(), settings).expect("the config directory was just created");
        }

        let provider = env.provider();
        App {
            x: X::new(&env.display),
            observer: RefCell::new(Observer::new(dirs.clone())),
            dirs,
            root,
            binary,
            options,
            window: None,
            starts: 0,
            spawned: std::cell::Cell::new(0),
            a11y: None,
            provider,
            env,
        }
    }

    fn start_window(&mut self) {
        self.starts += 1;
        let stderr = std::fs::File::create(self.stderr_file(self.starts)).expect("the root is writable");
        let mut command = Command::new(&self.binary);
        command.args(self.dirs.as_args()).args(&self.options.args);
        self.apply(&mut command);
        if let Some(cwd) = &self.options.cwd {
            command.current_dir(cwd);
        }
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr);
        self.window = Some(Proc::spawn("molf", &mut command));
        self.a11y = None;
    }

    fn stderr_file(&self, start: u32) -> PathBuf {
        self.root.join(format!("window-{start}.stderr"))
    }

    /// The environment every `molf` of this test runs with. What the test
    /// adds — stand-in agents first on `PATH`, their gates, a key — goes
    /// where a person's own goes: into the login shell's environment, which
    /// is the one the daemon gives its sessions. The window gets it
    /// too, as it would from that shell.
    fn apply(&self, command: &mut Command) {
        self.env.apply(command);
        let mut exports: Vec<(String, String)> = self.options.env.clone();
        // Into every session through the login shell — the daemon asks it
        // with a clean environment: how a test finds what it left
        // running (`procs::started_in`).
        exports.push((crate::procs::ROOT_VAR.into(), self.root.display().to_string()));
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

    /// The window is up when the display has it and the accessibility bus
    /// shows its first frame: registering and drawing are different moments.
    fn wait_ready(&mut self) {
        let pid = self.pid();
        wait_until("an X window of the application", STARTUP, || {
            self.assert_window_runs();
            (!self.x.windows_of(pid).is_empty()).then_some(())
        });
        let app = xa11y::App::by_pid_with(self.provider.clone(), pid, STARTUP)
            .unwrap_or_else(|err| panic!("the window never registered on the accessibility bus: {err}"));
        self.a11y = Some(app);
        self.wait_for(role::WINDOW, STARTUP);
    }

    /// A keystroke through the whole chain — X, GPUI, the daemon, the pty,
    /// the shell and back to an observer — before the test's first step. A
    /// window that is drawn but not yet connected would otherwise eat the
    /// test's first keys.
    fn round_trip(&self) {
        let marker = format!("r-{}", nonce());
        let win = self.main_window();
        wait_until("a session to type into", STARTUP, || self.sessions().filter(|s| !s.is_empty()));
        self.x.command(win, &format!("echo {marker}"));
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
        self.window.as_ref().expect("a window process was started").pid()
    }

    /// `kill -9` of the window process: what a crash of the window is.
    pub fn kill_window(&mut self) {
        if let Some(mut window) = self.window.take() {
            window.kill();
        }
        self.a11y = None;
    }

    /// Starts the window again with the same directories, as a person
    /// running `molf` after a crash would. No round trip: which session has
    /// the keyboard now is the restored layout's business.
    pub fn relaunch(&mut self) {
        self.start_window();
        self.wait_ready();
    }

    /// Waits for the window process to end by itself (`Quit`).
    pub fn wait_window_exit(&mut self, within: Duration) -> ExitStatus {
        let window = self.window.as_mut().expect("a window process was started");
        let status = window.wait_exit(within).unwrap_or_else(|| panic!("the window did not exit within {within:?}"));
        self.window = None;
        self.a11y = None;
        status
    }

    /// Another `molf` with this test's directories and environment, run to
    /// its end: the second start of `molf`.
    pub fn run_molf(&self, args: &[&str]) -> Finished {
        let mut command = Command::new(&self.binary);
        command.args(self.dirs.as_args()).args(args);
        self.apply(&mut command);
        procs::run("molf (second)", &mut command, STARTUP)
    }

    /// Starts one more `molf` without waiting for it.
    pub fn spawn_molf(&self, args: &[&str]) -> Proc {
        let mut command = Command::new(&self.binary);
        command.args(self.dirs.as_args()).args(args);
        self.apply(&mut command);
        // Kept: a process that neither leaves nor shows a window says why
        // only here.
        let number = self.spawned.get() + 1;
        self.spawned.set(number);
        let stderr =
            std::fs::File::create(self.root.join(format!("more-{number}.stderr"))).expect("the root is writable");
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr);
        Proc::spawn("molf (more)", &mut command)
    }

    /// The daemons serving this test's directories. They are nobody's
    /// children, so they are found by the directories in their command line.
    pub fn daemons(&self) -> Vec<u32> {
        procs::with_cmdline(|args| procs::is_daemon(args) && args.iter().any(|a| procs::mentions(a, &self.root)))
    }

    /// The workers under those daemons, found the same way.
    pub fn workers(&self) -> Vec<u32> {
        procs::with_cmdline(|args| procs::is_worker(args) && args.iter().any(|a| procs::mentions(a, &self.root)))
    }

    /// The sessions' holders, by the runtime directory their sockets are in.
    pub fn holders(&self) -> Vec<u32> {
        procs::with_cmdline(|args| procs::is_holder(args) && args.iter().any(|a| procs::mentions(a, &self.root)))
    }

    /// The tray's processes: the daemon's children, found the same way.
    pub fn trays(&self) -> Vec<u32> {
        procs::with_cmdline(|args| {
            args.iter().any(|a| a == "--tray") && args.iter().any(|a| procs::mentions(a, &self.root))
        })
    }

    /// Window processes of this test: not the daemon, its workers, the
    /// holders or the tray.
    pub fn windows_processes(&self) -> Vec<u32> {
        procs::with_cmdline(|args| {
            !procs::is_daemon(args)
                && !procs::is_worker(args)
                && !procs::is_holder(args)
                && !args.iter().any(|a| a == "--tray")
                && args.iter().any(|a| procs::mentions(a, &self.root))
        })
    }

    // ── The display ─────────────────────────────────────────────────────

    /// The mapped X windows of the window process.
    pub fn x_windows(&self) -> Vec<Win> {
        self.x.windows_of(self.pid())
    }

    /// The X window titled as layout window `number` is: `molf` while it
    /// is the only one, `molf — N` beside others.
    pub fn x_window(&self, number: u32) -> Win {
        wait_until(&format!("the X window of window {number}"), SOON, || {
            let windows = self.x_windows();
            let title = if windows.len() == 1 { "molf".to_string() } else { format!("molf — {number}") };
            windows.into_iter().find(|win| self.x.name(*win) == title)
        })
    }

    /// Window 1: the one every test starts with.
    pub fn main_window(&self) -> Win {
        self.x_window(1)
    }

    /// A chord into window 1.
    pub fn key(&self, chord: &str) {
        self.x.key(self.main_window(), chord);
    }

    /// A command line into the terminal that has window 1's keyboard.
    pub fn command(&self, line: &str) {
        self.x.command(self.main_window(), line);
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
    /// names the session. A whole line, so a typed command that merely
    /// contains the text does not count as its output.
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

    // ── What the window says ────────────────────────────────────────────

    /// The layout as last written to `windows.json`; `None` before the first
    /// write.
    pub fn layout(&self) -> Option<Workspace> {
        let text = std::fs::read_to_string(self.dirs.windows_state_file()).ok()?;
        let file: WindowsFile = serde_json::from_str(&text)
            .unwrap_or_else(|err| panic!("windows.json does not parse as the layout: {err}\n{text}"));
        Some(file.layout)
    }

    /// Waits until the written layout satisfies `test`. The window writes
    /// within 300 ms of a change, so this is where a test sees one.
    pub fn wait_layout(&self, what: &str, test: impl Fn(&Workspace) -> bool) -> Workspace {
        wait_until(what, SOON, || self.layout().filter(|layout| test(layout)))
    }

    /// When `windows.json` was last written.
    pub fn layout_written(&self) -> Option<SystemTime> {
        std::fs::metadata(self.dirs.windows_state_file()).and_then(|m| m.modified()).ok()
    }

    /// The layout as written after `since`: what a restarted window put back,
    /// not what the one before it left.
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

    pub fn a11y(&self) -> &xa11y::App {
        self.a11y.as_ref().expect("the window is up")
    }

    /// The whole accessibility tree, as a failure prints it.
    pub fn dump(&self) -> String {
        match &self.a11y {
            Some(app) => app.dump(None).unwrap_or_else(|err| format!("(the tree could not be read: {err})")),
            None => "(no window)".into(),
        }
    }

    /// Every element the selector matches right now. No waiting.
    pub fn all(&self, selector: &str) -> Vec<Element> {
        self.a11y().locator(selector).elements().unwrap_or_default()
    }

    /// Waits until the selector matches at least once. xa11y waits by itself
    /// when *acting* on an element, but reading is immediate.
    pub fn wait_for(&self, selector: &str, within: Duration) -> Vec<Element> {
        let started = std::time::Instant::now();
        loop {
            let found = self.all(selector);
            if !found.is_empty() {
                return found;
            }
            assert!(
                started.elapsed() < within,
                "nothing matched {selector:?} within {within:?}. The tree:\n{}",
                self.dump()
            );
            thread::sleep(crate::POLL);
        }
    }

    /// Exactly one element for the selector; anything else says so at once,
    /// with the tree.
    pub fn one(&self, selector: &str) -> Element {
        let found = self.wait_for(selector, SOON);
        assert_eq!(found.len(), 1, "{selector:?} matched {} elements. The tree:\n{}", found.len(), self.dump());
        found.into_iter().next().expect("one element")
    }

    /// Waits until the selector matches nothing.
    pub fn wait_gone(&self, selector: &str) {
        wait_until(&format!("{selector:?} gone"), SOON, || self.all(selector).is_empty().then_some(()));
    }

    /// The screen rectangle of the one element `selector` matches inside
    /// `win`, once it has stopped moving.
    ///
    /// A dialog of GPUI Kit slides in over 250 ms, and its buttons are
    /// in the tree from the first frame: a click at where "Cancel" was a
    /// frame ago lands on the overlay. So the bounds are read until two
    /// readings agree — the live `agent` scenario failed on exactly this.
    pub fn locate(&self, win: Win, selector: &str) -> xa11y::Rect {
        let window = crate::named(role::WINDOW, &self.x.name(win));
        let full = format!("{window} {selector}");
        let read = || {
            let element = self.one(&full);
            element.data().bounds.unwrap_or_else(|| panic!("{selector:?} has no bounds. The tree:\n{}", self.dump()))
        };
        let started = std::time::Instant::now();
        let mut last = read();
        loop {
            thread::sleep(crate::POLL);
            let now = read();
            if now == last {
                break;
            }
            assert!(started.elapsed() < SOON, "{selector:?} kept moving for {SOON:?}. The tree:\n{}", self.dump());
            last = now;
        }
        // AT-SPI reports bounds relative to the window, not to the screen:
        // GPUI has `a11y_update_window_bounds` for X11 and never calls it, so
        // AccessKit never learns where the window is. The offset is therefore
        // taken from the window's own node against where the display says the
        // window is — zero the day GPUI starts reporting screen coordinates,
        // and right either way.
        let (x, y, _, _) = self.x.geometry(win).expect("a mapped window has a geometry");
        let (left, top) = self.one(&window).data().bounds.map_or((0, 0), |bounds| (bounds.x, bounds.y));
        xa11y::Rect { x: last.x + x - left, y: last.y + y - top, ..last }
    }

    /// A click with the mouse on the one element `selector` matches in
    /// window 1.
    pub fn click(&self, selector: &str) {
        self.click_in(self.main_window(), selector);
    }

    /// [`App::click`] in any window.
    pub fn click_in(&self, win: Win, selector: &str) {
        let (x, y) = crate::centre(self.locate(win, selector));
        self.x.move_to(x, y);
        self.x.click(1, 1);
    }

    /// The middle of a cell of the terminal in window 1, which shows
    /// `session`, with the keyboard in that window.
    pub fn cell(&self, session: SessionId, col: i32, row: i32) -> (i32, i32) {
        let info = self.observer().session(session).expect("the session is there");
        let win = self.main_window();
        let terminal = self.locate(win, &crate::named(role::TERMINAL, "Terminal"));
        let (width, height) = (terminal.width as i32 / info.cols as i32, terminal.height as i32 / info.rows as i32);
        self.x.focus(win);
        (terminal.x + width * col + width / 2, terminal.y + height * row + height / 2)
    }

    /// A command of the palette, by the words a person types there.
    pub fn palette(&self, command: &str) {
        let win = self.main_window();
        self.key("ctrl+shift+p");
        self.x.type_text(win, command);
        self.key("Return");
    }

    /// The settings window, opened from the palette.
    pub fn open_settings(&self) -> Win {
        let before = self.x_windows();
        self.palette("Settings");
        wait_until("the settings window", SOON, || self.x_windows().into_iter().find(|win| !before.contains(win)))
    }

    /// A left-button drag as a hand makes one: press, eight steps, release.
    /// The steps are what GPUI needs to see a drag begin (it waits for the
    /// pointer to travel) and to follow it across windows.
    pub fn drag(&self, from: (i32, i32), to: (i32, i32)) {
        self.x.move_to(from.0, from.1);
        self.x.button_down(1);
        const STEPS: i32 = 8;
        for step in 1..=STEPS {
            let x = from.0 + (to.0 - from.0) * step / STEPS;
            let y = from.1 + (to.1 - from.1) * step / STEPS;
            self.x.move_to(x, y);
        }
        self.x.button_up(1);
    }

    /// Waits for a line that is exactly `line` in the text some terminal
    /// shows the accessibility bus: the window's own copy of a screen, read
    /// the way a screen reader reads it.
    pub fn wait_terminal_line(&self, line: &str) {
        wait_until(&format!("the line {line:?} in a terminal's accessible text"), SOON, || {
            self.all(role::TERMINAL)
                .iter()
                .filter_map(|terminal| terminal.data().value.clone())
                .any(|text| text.lines().any(|l| l.trim() == line))
                .then_some(())
        });
    }

    /// The names of the elements a selector matches now.
    pub fn names(&self, selector: &str) -> Vec<String> {
        self.all(selector).iter().filter_map(|e| e.data().name.clone()).collect()
    }

    pub fn notifications(&self) -> Vec<Notification> {
        self.env.notifications()
    }

    /// The display as it is now, for a person to look at, when
    /// `MOLF_LIVE_SHOTS` names a directory for it.
    pub fn shot(&self, name: &str) {
        if let Some(dir) = std::env::var_os("MOLF_LIVE_SHOTS") {
            self.x.screenshot(&Path::new(&dir).join(name).with_extension("png"));
        }
    }

    // ── Evidence ────────────────────────────────────────────────────────

    /// What a failed test leaves for whoever reads the failure, in
    /// `target/live-out/<test>/`.
    fn keep_evidence(&self) {
        let test = thread::current().name().unwrap_or("test").replace("::", "-");
        let out = target_dir().join("live-out").join(&test);
        let _ = std::fs::remove_dir_all(&out);
        if std::fs::create_dir_all(&out).is_err() {
            return;
        }
        let _ = self.x.screenshot(&out.join("screen.png"));
        let _ = std::fs::write(out.join("tree.txt"), self.dump());
        let _ = std::fs::copy(self.dirs.windows_state_file(), out.join("windows.json"));
        let _ = std::fs::copy(self.dirs.daemon_log(), out.join("daemon.log"));
        for entry in std::fs::read_dir(&self.root).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "stderr") {
                let _ = std::fs::copy(&path, out.join(entry.file_name()));
            }
        }
        let mut screens = String::new();
        for session in self.sessions().unwrap_or_default() {
            let screen = self.screen(session.id).unwrap_or_default();
            screens.push_str(&format!("── {} {:?} ({:?})\n{screen}\n", session.id, session.name, session.agent));
        }
        let _ = std::fs::write(out.join("screens.txt"), screens);
        let _ = std::fs::write(out.join("notifications.txt"), format!("{:#?}", self.notifications()));
        eprintln!("live: evidence of the failure is in {}", out.display());
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if thread::panicking() {
            self.keep_evidence();
        }
        // The daemon detached on purpose: it is asked to stop, and whatever
        // still runs out of this test's directories is killed after.
        if let Ok(mut observer) = self.observer.try_borrow_mut() {
            observer.shutdown();
        }
        self.kill_window();
        procs::sweep(&self.root);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// `molf-server` of the build under test, beside the window.
pub fn server_binary() -> PathBuf {
    app_binary().with_file_name("molf-server")
}

/// The application under test: the one `cargo xtask live` built and named,
/// or, run any other way, one this process builds.
///
/// Not simply whatever lies at `target/debug/molf`. `cargo test` of the
/// workspace builds that path too, with the features of `molf`'s
/// dev-dependencies — GPUI's `test-support`, whose leak detector panics at
/// exit over one terminal handle per window (seen live; most likely the
/// focused terminal's input handler, which the platform window holds past
/// the entities) — and a test of that binary tests something no person
/// runs. `CARGO_BIN_EXE_*` only exists for binaries of the same package, so
/// the build is asked for by name, the way `xtask` asks: afterwards the
/// path holds the plain build again.
fn app_binary() -> PathBuf {
    static BUILT: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();
    if let Some(named) = std::env::var_os("MOLF_APP_BIN").map(PathBuf::from) {
        // The server too: the window starts the one beside its own
        // executable.
        refuse_stale(&named);
        refuse_stale(&named.with_file_name("molf-server"));
        return named;
    }
    // Once per test binary: the tests beside this one wait for the same build.
    BUILT
        .get_or_init(|| {
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let built = Command::new(cargo)
                .current_dir(&workspace)
                .args(["build", "-p", "molf", "-p", "molf-server", "-p", "molf-hold"])
                .status()
                .map_err(|err| format!("cargo did not run: {err}"))?;
            if !built.success() {
                return Err(format!("`cargo build -p molf -p molf-server` failed: {built}"));
            }
            Ok(target_dir().join("debug").join("molf"))
        })
        .clone()
        .unwrap_or_else(|err| panic!("no application to test: {err}"))
}

pub fn target_dir() -> PathBuf {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    match std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
        Some(dir) if dir.is_relative() => workspace.join(dir),
        Some(dir) => dir,
        None => workspace.join("target"),
    }
}

/// A binary named by `MOLF_APP_BIN` that is older than a source it was built
/// from is a build that was not run, and testing it would check yesterday's
/// code under today's name. Cargo lists those sources next to the binary
/// (`molf.d`), so the comparison is exact: no guessing which crates the
/// binary depends on.
fn refuse_stale(binary: &Path) {
    let built = std::fs::metadata(binary)
        .and_then(|m| m.modified())
        .unwrap_or_else(|err| panic!("no application at {}: {err} — `cargo xtask live` builds it", binary.display()));
    let Ok(deps) = std::fs::read_to_string(binary.with_extension("d")) else { return };
    let newer: Option<(SystemTime, &str)> = deps
        .lines()
        .filter_map(|line| line.split_once(": ").map(|(_, sources)| sources))
        .flat_map(str::split_whitespace)
        .filter_map(|source| Some((std::fs::metadata(source).ok()?.modified().ok()?, source)))
        .filter(|(modified, _)| *modified > built)
        .max();
    if let Some((_, source)) = newer {
        panic!("{} is older than {source} — run `cargo xtask live`, which builds it first", binary.display());
    }
}

/// `/tmp` and short on purpose: the runtime directory holds the daemon's
/// socket, and a unix socket path is capped near 108 bytes.
const ROOT_PREFIX: &str = "/tmp/molf-live-";

fn fresh_root() -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let root = PathBuf::from(format!("{ROOT_PREFIX}{}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
    // A pid comes round again; what an earlier run with it left is not ours.
    procs::sweep(&root);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap_or_else(|err| panic!("could not create {}: {err}", root.display()));
    root
}

/// Roots of runs that died without their `Drop` (a killed test binary): their
/// daemons and shells are swept and the directories removed. Only roots of
/// processes that are gone — a test running beside this one keeps its own.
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
