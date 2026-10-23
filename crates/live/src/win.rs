//! Layer 3 on Windows (spec/windows.md, slice 3): the built application on
//! the desktop of the stand's logged-on user, driven over the daemon's
//! protocol and observed through it, its files, the desktop's list of
//! windows and the accessibility tree GPUI gives UI Automation.
//!
//! Unlike macOS, nothing here needs a permission a dialog grants: UIA and
//! `SendInput` work for any process on the same desktop. What they need is
//! the desktop itself — a process started over ssh lives in Session 0 and
//! sees no window — so the tests run through the stand's bridge
//! (`cargo xtask windows-live layer3`, or `cargo xtask windows desk -- …`).
//!
//! One desktop for every test, and the keyboard goes to whichever window is
//! in front: the scenarios run one at a time (`--test-threads=1`), as the
//! plan says, and type over the protocol unless a key is what is tested.
//!
//! Every test has its own root under `%TEMP%\molf-live-<pid>-<n>` with the
//! three directories, and its processes are found by that root in their
//! command line, as on macOS. Windows has no death signal for a parent's
//! end: `Drop` stops the daemon over the protocol and ends what is left by
//! the root, and the next run sweeps the roots of runs that died.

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
pub use xa11y::{Element, Rect};

use crate::{POLL, SOON, STARTUP, nonce, observer::Observer, poll, role, wait_until};

const ROOT_PREFIX: &str = "molf-live-";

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
    /// Whether the daemon starts the tray.
    pub tray: bool,
}

/// `windows.json` as the window writes it.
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
    provider: Arc<dyn xa11y::Provider>,
    a11y: Option<xa11y::App>,
}

impl App {
    pub fn launch() -> App {
        Self::launch_with(Options::default())
    }

    /// Starts the window, waits for the daemon, the window on the desktop
    /// and in UIA, and one line typed and echoed through the whole chain.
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
        std::fs::write(dirs.daemon_file(), daemon_json(options.tray)).expect("the config directory was just created");
        if let Some(settings) = &options.settings {
            std::fs::write(dirs.settings_file(), settings).expect("the config directory was just created");
        }
        let provider = xa11y::create_provider().unwrap_or_else(|err| panic!("no UI Automation: {err}"));
        App {
            observer: RefCell::new(Observer::new(dirs.socket())),
            dirs,
            root,
            binary,
            options,
            window: None,
            starts: 0,
            spawned: Cell::new(0),
            typist: RefCell::new(None),
            provider,
            a11y: None,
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
        self.a11y = None;
    }

    fn stderr_file(&self, start: u32) -> PathBuf {
        self.root.join(format!("window-{start}.stderr"))
    }

    /// The environment every `molf` of this test runs with.
    fn apply(&self, command: &mut Command) {
        command.env("MOLF_LOG", "info");
        if let Some(dir) = &self.options.path_prepend {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let joined = std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&path)))
                .expect("PATH entries without a semicolon");
            command.env("PATH", joined);
        }
        command.envs(self.options.env.iter().map(|(k, v)| (k, v)));
        for (name, dir) in &self.options.dirs_in_root {
            let dir = self.root.join(dir);
            std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("could not create {}: {err}", dir.display()));
            command.env(name, dir);
        }
    }

    /// The window is up when the daemon answers, the desktop shows a window
    /// of the process, UIA has its tree, and the layout has been written
    /// with bounds.
    fn wait_ready(&mut self) {
        let pid = self.pid();
        wait_until("the daemon to answer", STARTUP, || {
            self.assert_window_runs();
            self.observer().answers().then_some(())
        });
        wait_until("a window of the application on the desktop", STARTUP, || {
            self.assert_window_runs();
            (!windows::of(pid).is_empty()).then_some(())
        });
        let app = xa11y::App::by_pid_with(self.provider.clone(), pid, STARTUP)
            .unwrap_or_else(|err| panic!("the window never showed in UI Automation: {err}"));
        self.a11y = Some(app);
        self.wait_for(role::WINDOW, STARTUP);
        wait_until("the layout written with bounds", STARTUP, || {
            self.layout().filter(|l| l.windows().iter().all(|w| w.bounds.is_some()))
        });
    }

    /// One line through the whole chain — the daemon, the pseudoconsole,
    /// the shell and back to an observer — before the test's first step.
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

    /// The window program under test.
    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// The directory everything of this test lives under.
    pub fn root(&self) -> &Path {
        &self.root
    }

    // ── The window process ──────────────────────────────────────────────

    pub fn pid(&self) -> u32 {
        self.window.as_ref().expect("a window process was started").id()
    }

    /// `TerminateProcess` of the window: what a crash of the window is.
    pub fn kill_window(&mut self) {
        if let Some(mut window) = self.window.take() {
            procs::kill(window.id());
            let _ = window.wait();
        }
        self.a11y = None;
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
        self.a11y = None;
        status
    }

    /// `molf` typed in a terminal and run to its end: `molf.com` beside the
    /// window's `molf.exe` (D279), with this test's directories and
    /// environment — the second start of A1, or `--status` and `--stop`.
    pub fn run_molf(&self, args: &[&str]) -> Finished {
        let mut command = Command::new(self.binary.with_file_name("molf-com.exe"));
        command.args(self.dirs.as_args()).args(args);
        self.apply(&mut command);
        command.stdin(Stdio::null());
        let output = command.output().unwrap_or_else(|err| panic!("could not start molf.com {args:?}: {err}"));
        Finished {
            status: output.status,
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// Starts one more `molf.exe` without waiting for it.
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
    /// directories in their command line.
    pub fn daemons(&self) -> Vec<u32> {
        procs::with_cmdline(|name, line| {
            name.eq_ignore_ascii_case("molf-server.exe")
                && line.contains(" daemon")
                && procs::mentions(line, &self.root)
        })
    }

    /// The daemons' workers (DM15), under their masters.
    pub fn workers(&self) -> Vec<u32> {
        procs::with_cmdline(|name, line| {
            name.eq_ignore_ascii_case("molf-server.exe")
                && line.contains(" worker")
                && procs::mentions(line, &self.root)
        })
    }

    /// The holders of this test's sessions (WIN9a): their command line
    /// names its runtime directory.
    pub fn holders(&self) -> Vec<u32> {
        procs::with_cmdline(|name, line| {
            name.eq_ignore_ascii_case("molf-hold.exe") && procs::mentions(line, &self.root)
        })
    }

    /// The tray's processes (TR2), found the same way.
    pub fn trays(&self) -> Vec<u32> {
        procs::with_cmdline(|_, line| line.contains("--tray") && procs::mentions(line, &self.root))
    }

    /// Every `molf.exe` of this test that is not the tray.
    pub fn windows_processes(&self) -> Vec<u32> {
        procs::with_cmdline(|name, line| {
            name.eq_ignore_ascii_case("molf.exe") && procs::mentions(line, &self.root) && !line.contains("--tray")
        })
    }

    /// The daemon's log so far.
    pub fn daemon_log(&self) -> String {
        std::fs::read_to_string(self.dirs.daemon_log()).unwrap_or_default()
    }

    /// What the window wrote to its stderr since its last start: its log.
    pub fn window_log(&self) -> String {
        std::fs::read_to_string(self.stderr_file(self.starts)).unwrap_or_default()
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
    /// window sends when a key is pressed in it (T4).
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

    pub fn a11y(&self) -> &xa11y::App {
        self.a11y.as_ref().expect("the window is up")
    }

    /// The whole tree, as a failure prints it.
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

    /// Waits until the selector matches at least once.
    pub fn wait_for(&self, selector: &str, within: Duration) -> Vec<Element> {
        let started = Instant::now();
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
            std::thread::sleep(POLL);
        }
    }

    /// Waits for a line that is exactly `line` in the text some terminal
    /// gives UI Automation: the window's own copy of a screen, read the way
    /// Narrator reads it.
    pub fn wait_terminal_line(&self, line: &str) {
        let found = crate::poll(SOON, || {
            self.all(role::TERMINAL)
                .iter()
                .filter_map(|terminal| terminal.data().value.clone())
                .any(|text| text.lines().any(|l| l.trim() == line))
                .then_some(())
        });
        assert!(
            found.is_some(),
            "the line {line:?} never showed in a terminal's accessible text. The tree:\n{}",
            self.dump()
        );
    }

    /// A click in the middle of the first element `selector` matches, once
    /// there is one: a hand's press of a button.
    pub fn press(&self, selector: &str) {
        let found = self.wait_for(selector, SOON).into_iter().next().expect("wait_for found one");
        let bounds = found.data().bounds.unwrap_or_else(|| panic!("{selector} has no bounds"));
        self.click((bounds.x + bounds.width as i32 / 2, bounds.y + bounds.height as i32 / 2));
    }

    /// Text typed into molf's window in front, without Enter.
    pub fn type_text(&self, text: &str) {
        self.to_front();
        let input = xa11y::input_sim().unwrap_or_else(|err| panic!("no SendInput: {err}"));
        input.keyboard().type_text(text).unwrap_or_else(|err| panic!("typing failed: {err}"));
    }

    /// Keys by their virtual key codes, each `(key, down)`, through the
    /// keyboard layout of the window in front — unlike `type_text`, which
    /// hands over characters and asks no layout.
    pub fn virtual_keys(&self, keys: &[(u16, bool)]) {
        self.to_front();
        windows::send_virtual_keys(keys);
    }

    /// The German layout for molf's window in front: AltGr and dead keys
    /// are its own there.
    pub fn german_keyboard(&self) {
        self.to_front();
        let top = windows::of(self.pid()).into_iter().next().expect("a window of molf's");
        windows::switch_layout(top.hwnd, "00000407");
    }

    /// A left-button drag as a hand makes one, over most of a second: GPUI
    /// waits for the pointer to travel before a drag begins.
    pub fn drag(&self, from: (i32, i32), to: (i32, i32)) {
        let input = xa11y::input_sim().unwrap_or_else(|err| panic!("no SendInput: {err}"));
        let options = xa11y::DragOptions::new().duration(Duration::from_millis(800));
        input.mouse().drag_with(from, to, options).unwrap_or_else(|err| panic!("the drag failed: {err}"));
    }

    /// Types into the window in front with the keyboard, as a hand does:
    /// `SendInput`, molf's window brought forward first if it is not.
    pub fn keys(&self, text: &str) {
        self.to_front();
        let input = xa11y::input_sim().unwrap_or_else(|err| panic!("no SendInput: {err}"));
        input.keyboard().type_text(text).unwrap_or_else(|err| panic!("typing failed: {err}"));
        input.keyboard().press(xa11y::Key::Enter).unwrap_or_else(|err| panic!("Enter failed: {err}"));
    }

    /// A chord with the keyboard into molf's window in front:
    /// `chord('t', &[Key::Ctrl, Key::Shift])`.
    pub fn chord(&self, key: char, held: &[xa11y::Key]) {
        self.to_front();
        let input = xa11y::input_sim().unwrap_or_else(|err| panic!("no SendInput: {err}"));
        input.keyboard().chord(xa11y::Key::Char(key), held).unwrap_or_else(|err| panic!("{key} failed: {err}"));
    }

    /// How many of molf's toasts the shell holds that say `text`: its
    /// notification history for molf's app identity (WIN17), read through
    /// WinRT from PowerShell. A toast on screen is out of UI Automation's
    /// and `EnumWindows`'s reach — the shell keeps it in a band of its own.
    pub fn toasts_saying(&self, text: &str) -> usize {
        let script = "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, \
                      ContentType = WindowsRuntime] | Out-Null; \
                      [Windows.UI.Notifications.ToastNotificationManager]::History.GetHistory('molf.app') \
                      | ForEach-Object { $_.Content.GetXml() + [char]0 }";
        let out =
            Command::new("powershell").args(["-NoProfile", "-Command", script]).output().expect("powershell runs");
        String::from_utf8_lossy(&out.stdout).split('\0').filter(|toast| toast.contains(text)).count()
    }

    // ── The tray ─────────────────────────────────────────────────────────

    /// The tray's menu, opened as a right click on its icon opens it — the
    /// icon itself sits in Windows 11's overflow, out of the test's reach:
    /// the shell's callback message to the tray's hidden window. Its items
    /// and where each is on the screen, read from the menu itself: UI
    /// Automation shows a popup menu as nobody's application, and xa11y
    /// finds no process for it.
    pub fn tray_menu(&self, tray: u32) -> Vec<(String, (i32, i32))> {
        let window = wait_until("the tray's window", SOON, || windows::hidden_of_class(tray, "MolfTray"));
        // What Explorer does before it tells an icon of a click: lets its
        // process come to the front, or the menu cannot take the mouse and
        // closes on the first click without a choice. Ours to give after
        // an input of our own.
        let input = xa11y::input_sim().unwrap_or_else(|err| panic!("no SendInput: {err}"));
        input.mouse().move_to(windows::cursor()).unwrap_or_else(|err| panic!("the pointer did not move: {err}"));
        windows::allow_foreground(tray);
        windows::post_context_menu(window);
        let menu = wait_until("the tray's menu on screen", SOON, || windows::hidden_of_class(tray, "#32768"));
        wait_until("the tray's menu items", SOON, || {
            let items = windows::menu_items(menu);
            (!items.is_empty()).then_some(items)
        })
    }

    /// A left click at `at` on the screen, as a hand makes it: there first,
    /// a moment for what is under the pointer to see it, then the click.
    pub fn click(&self, at: (i32, i32)) {
        let input = xa11y::input_sim().unwrap_or_else(|err| panic!("no SendInput: {err}"));
        input.mouse().move_to(at).unwrap_or_else(|err| panic!("the pointer did not move to {at:?}: {err}"));
        std::thread::sleep(Duration::from_millis(300));
        input.mouse().click(at).unwrap_or_else(|err| panic!("the click at {at:?} failed: {err}"));
    }

    /// The window of this test's molf in front of everything, so that the
    /// keyboard's next keys are its: the topmost of its windows, brought
    /// forward by the test after an input of its own, which is what lets a
    /// process do that on Windows. Another program's window — an Explorer
    /// a previous run opened — would take the keys otherwise.
    /// Nothing when a window of molf's is in front already: which of its
    /// windows and which of its terminals have the keyboard is molf's to
    /// say — a torn-off tab's, the new one's. Brought forward, the window
    /// gives the keyboard to its terminal itself; asked through UIA, the
    /// first terminal found would be another window's.
    fn to_front(&self) {
        if windows::foreground_owner() == Some(self.pid()) {
            return;
        }
        // A click on its title bar, as a person brings a window forward: the
        // shell's own panels hold the front after Explorer restarts or a
        // toast, and `SetForegroundWindow` — plain, with joined input, after
        // Alt — an activation or a focus through UI Automation are all
        // refused then (each tried on the stand). Input is not.
        let top = windows::of(self.pid()).into_iter().next().expect("a window of molf's on the desktop");
        self.click(windows::title_bar(top.hwnd));
        let front = poll(SOON, || (windows::foreground_owner() == Some(self.pid())).then_some(()));
        assert!(
            front.is_some(),
            "molf's window would not come to the front; in front: {:?}",
            windows::foreground_owner().map(|pid| (pid, molf_platform::windows::inspect::image(pid)))
        );
    }

    /// Ends Explorer and starts it again, as an Explorer that crashed comes
    /// back: the taskbar is made anew and says so with `TaskbarCreated`.
    pub fn restart_explorer(&self) {
        let ended = Command::new("taskkill").args(["/f", "/im", "explorer.exe"]).output().expect("taskkill runs");
        assert!(ended.status.success(), "Explorer did not end: {ended:?}");
        let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        // Not waited for: the shell outlives every test, as it should. Not
        // in the test's folder either: Explorer would hold it for the rest of
        // the desktop's life, and the next copy of the tree could not
        // replace it.
        #[allow(clippy::zombie_processes, reason = "the shell is the desktop's, not the test's")]
        Command::new(windows.join("explorer.exe")).current_dir(&windows).spawn().expect("Explorer starts");
    }

    // ── What the desktop says ───────────────────────────────────────────

    /// The visible top-level windows of the window process.
    pub fn windows_on_screen(&self) -> Vec<windows::OnScreen> {
        windows::of(self.pid())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.a11y = None;
        if let Some(mut window) = self.window.take() {
            procs::kill(window.id());
            let _ = window.wait();
        }
        // The daemon leaves on request and takes the tray and the shells
        // with it; whatever stayed goes by the root.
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

/// The daemon's configuration of every test: `cmd.exe`, which reads no
/// profile of the person's, voice on as on Linux, and the tray only where
/// asked.
pub fn daemon_json(tray: bool) -> String {
    let cmd = std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
    serde_json::json!({ "terminal": { "shell": cmd }, "voice": { "enabled": true }, "tray": tray }).to_string()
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

/// The application to test: `MOLF_APP_BIN` (what `windows-live` sets),
/// otherwise built once per test binary — with the programs that lie beside
/// it on Windows: the console `molf.com`.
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
                .args(["build", "-p", "molf", "-p", "molf-server", "-p", "molf-com"])
                .status()
                .map_err(|err| format!("cargo did not run: {err}"))?;
            if !built.success() {
                return Err(format!("`cargo build` of the application failed: {built}"));
            }
            let target = match std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
                Some(dir) if dir.is_relative() => workspace.join(dir),
                Some(dir) => dir,
                None => workspace.join("target"),
            };
            Ok(target.join("debug").join("molf.exe"))
        })
        .clone()
        .unwrap_or_else(|err| panic!("no application to test: {err}"))
}

fn fresh_root() -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "{ROOT_PREFIX}{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    procs::sweep(&root);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap_or_else(|err| panic!("could not create {}: {err}", root.display()));
    root
}

/// Roots of runs that died without their `Drop`: swept and removed, but only
/// those of test processes that are gone.
fn sweep_stale_roots() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(rest) = name.to_str().and_then(|n| n.strip_prefix(ROOT_PREFIX)) else { continue };
        let Some(pid) = rest.split('-').next().and_then(|pid| pid.parse::<u32>().ok()) else { continue };
        if pid != std::process::id() && !procs::alive(pid) {
            procs::sweep(&path);
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Processes: a Toolhelp snapshot for the table, the command line from each
/// process's own parameters.
pub mod procs {
    use std::{
        path::Path,
        process::{Child, Command},
    };

    use molf_platform::windows::inspect;

    pub fn spawn(label: &str, command: &mut Command) -> Child {
        command.spawn().unwrap_or_else(|err| panic!("could not start {label} ({:?}): {err}", command.get_program()))
    }

    /// `(pid, parent, program name, command line)` of every process this
    /// user may read.
    pub fn table() -> Vec<(u32, u32, String, String)> {
        inspect::snapshot()
            .into_iter()
            .map(|entry| {
                let line = inspect::full_command_line(entry.pid).unwrap_or_default();
                (entry.pid, entry.parent, entry.name, line)
            })
            .collect()
    }

    /// The pids whose program name and command line satisfy `wanted`, this
    /// process aside.
    pub fn with_cmdline(wanted: impl Fn(&str, &str) -> bool) -> Vec<u32> {
        let own = std::process::id();
        table()
            .into_iter()
            .filter(|(pid, _, name, line)| *pid != own && wanted(name, line))
            .map(|(pid, _, _, _)| pid)
            .collect()
    }

    /// Whether a command line names a path under `root`. Paths on Windows
    /// compare without case.
    pub fn mentions(line: &str, root: &Path) -> bool {
        line.to_lowercase().contains(&root.to_string_lossy().to_lowercase())
    }

    /// The processes below `pid`, however deep: a session's shell and what
    /// it runs are the daemon's descendants. A pid Windows reused for a
    /// younger process is not a child (`inspect::children`).
    pub fn descendants(pid: u32) -> Vec<(u32, String)> {
        let all = inspect::snapshot();
        let mut found: Vec<(u32, String)> = Vec::new();
        let mut parents = vec![pid];
        while let Some(parent) = parents.pop() {
            for child in inspect::children(&all, parent) {
                if !found.iter().any(|(pid, _)| *pid == child.pid) {
                    found.push((child.pid, inspect::command_line(child.pid).unwrap_or(child.name)));
                    parents.push(child.pid);
                }
            }
        }
        found
    }

    /// Ends every process whose command line names `root`, and what runs
    /// below each — no process group takes them along on Windows — and
    /// reports how many were named.
    pub fn sweep(root: &Path) -> usize {
        let found = with_cmdline(|_, line| mentions(line, root));
        for pid in &found {
            for (below, _) in descendants(*pid) {
                kill(below);
            }
            kill(*pid);
        }
        found.len()
    }

    pub fn kill(pid: u32) {
        let _ = molf_platform::process::kill(pid);
    }

    pub fn alive(pid: u32) -> bool {
        molf_platform::process::alive(pid)
    }

    pub fn parent_of(pid: u32) -> Option<u32> {
        inspect::snapshot().into_iter().find(|entry| entry.pid == pid).map(|entry| entry.parent)
    }
}

/// The desktop's top-level windows: what a person sees in the taskbar.
pub mod windows {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT},
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetCursorPos,
            GetForegroundWindow, GetMenuItemCount, GetMenuItemRect, GetMenuStringW, GetWindow, GetWindowLongPtrW,
            GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HMENU, IsWindowVisible, MF_BYPOSITION,
            MN_GETHMENU, PostMessageW, SendMessageW, WM_APP, WM_CONTEXTMENU, WM_INPUTLANGCHANGEREQUEST,
            WS_EX_TOOLWINDOW,
        },
    };

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct OnScreen {
        pub owner: u32,
        pub hwnd: isize,
        pub title: String,
    }

    /// Every visible, unowned window that is not a tool window — the tray's
    /// hidden window and GPUI's helper windows aside.
    pub fn all() -> Vec<OnScreen> {
        unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> i32 {
            // SAFETY: `found` is the Vec passed below, alive for the call.
            let found = unsafe { &mut *(found as *mut Vec<OnScreen>) };
            // SAFETY: a window handle the system hands to the callback.
            unsafe {
                let tool = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0;
                if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() || tool {
                    return 1;
                }
                let mut owner = 0u32;
                GetWindowThreadProcessId(hwnd, &mut owner);
                let mut title = [0u16; 256];
                let len = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
                found.push(OnScreen { owner, hwnd: hwnd as isize, title: String::from_utf16_lossy(&title[..len]) });
            }
            1
        }
        let mut found: Vec<OnScreen> = Vec::new();
        // SAFETY: the callback only touches `found`, which outlives the call.
        unsafe { EnumWindows(Some(each), &mut found as *mut Vec<OnScreen> as LPARAM) };
        found
    }

    /// The windows of one process.
    pub fn of(pid: u32) -> Vec<OnScreen> {
        all().into_iter().filter(|w| w.owner == pid).collect()
    }

    /// A top-level window of `pid` with the window class `class`, shown or
    /// not: the tray's own is never shown.
    pub fn hidden_of_class(pid: u32, class: &str) -> Option<isize> {
        struct Search {
            pid: u32,
            class: Vec<u16>,
            found: Option<isize>,
        }
        unsafe extern "system" fn each(hwnd: HWND, search: LPARAM) -> i32 {
            // SAFETY: `search` is the struct passed below, alive for the call.
            let search = unsafe { &mut *(search as *mut Search) };
            let mut owner = 0u32;
            let mut class = [0u16; 64];
            // SAFETY: a window handle the system hands to the callback.
            let len = unsafe {
                GetWindowThreadProcessId(hwnd, &mut owner);
                GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32)
            };
            if owner == search.pid && class[..len.max(0) as usize] == search.class[..] {
                search.found = Some(hwnd as isize);
                return 0;
            }
            1
        }
        let mut search = Search { pid, class: class.encode_utf16().collect(), found: None };
        // SAFETY: the callback only touches `search`, which outlives the call.
        unsafe { EnumWindows(Some(each), &mut search as *mut Search as LPARAM) };
        search.found
    }

    /// The class, the title and whether it is shown, of every top-level
    /// window of `pid`: what a failure about that process prints, and how a
    /// toast is found.
    pub fn classes_of(pid: u32) -> Vec<(String, String, bool)> {
        type Found = (u32, Vec<(String, String, bool)>);
        unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> i32 {
            // SAFETY: `found` is the pair passed below, alive for the call.
            let (pid, found) = unsafe { &mut *(found as *mut Found) };
            let mut owner = 0u32;
            let (mut class, mut title) = ([0u16; 64], [0u16; 128]);
            // SAFETY: a window handle the system hands to the callback.
            unsafe {
                GetWindowThreadProcessId(hwnd, &mut owner);
                if owner == *pid {
                    let class_len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
                    let title_len = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
                    found.push((
                        String::from_utf16_lossy(&class[..class_len]),
                        String::from_utf16_lossy(&title[..title_len]),
                        IsWindowVisible(hwnd) != 0,
                    ));
                }
            }
            1
        }
        let mut found: Found = (pid, Vec::new());
        // SAFETY: the callback only touches `found`, which outlives the call.
        unsafe { EnumWindows(Some(each), &mut found as *mut Found as LPARAM) };
        found.1
    }

    /// The items of the popup menu window `menu` — its text, and the middle
    /// of its rectangle on the screen — separators left out.
    pub fn menu_items(menu: isize) -> Vec<(String, (i32, i32))> {
        // SAFETY: plain calls about a menu window of this session; the
        // buffers outlive them.
        unsafe {
            let handle = SendMessageW(menu as HWND, MN_GETHMENU, 0, 0) as HMENU;
            if handle.is_null() {
                return Vec::new();
            }
            let count = GetMenuItemCount(handle).max(0) as u32;
            (0..count)
                .filter_map(|index| {
                    let mut text = [0u16; 128];
                    let len = GetMenuStringW(handle, index, text.as_mut_ptr(), text.len() as i32, MF_BYPOSITION);
                    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                    if len <= 0 || GetMenuItemRect(std::ptr::null_mut(), handle, index, &mut rect) == 0 {
                        return None;
                    }
                    let name = String::from_utf16_lossy(&text[..len as usize]);
                    Some((name, ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2)))
                })
                .collect()
        }
    }

    /// Where the pointer is.
    pub fn cursor() -> (i32, i32) {
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: a point to fill.
        unsafe { GetCursorPos(&mut at) };
        (at.x, at.y)
    }

    /// The process whose window has the keyboard.
    pub fn foreground_owner() -> Option<u32> {
        // SAFETY: plain calls; a null window owns nothing.
        unsafe {
            let window = GetForegroundWindow();
            if window.is_null() {
                return None;
            }
            let mut owner = 0u32;
            GetWindowThreadProcessId(window, &mut owner);
            Some(owner)
        }
    }

    /// A point in the title bar of `window`: its middle, a little below the
    /// top edge — where a click brings a window forward and does nothing else.
    pub fn title_bar(window: isize) -> (i32, i32) {
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: a rectangle to fill for a window of this desktop.
        unsafe { GetWindowRect(window as HWND, &mut rect) };
        ((rect.left + rect.right) / 2, rect.top + 12)
    }

    /// The rectangle of `window` on the screen: left, top, right, bottom.
    pub fn rect(window: isize) -> (i32, i32, i32, i32) {
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: a rectangle to fill for a window of this desktop.
        unsafe { GetWindowRect(window as HWND, &mut rect) };
        (rect.left, rect.top, rect.right, rect.bottom)
    }

    /// Asks `window`'s thread to type with keyboard layout `id` (`00000407`
    /// is German), as the language switch in the taskbar does.
    pub fn switch_layout(window: isize, id: &str) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{KLF_ACTIVATE, LoadKeyboardLayoutW};
        let id: Vec<u16> = id.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated layout id; a message to a window of this
        // desktop.
        unsafe {
            let layout = LoadKeyboardLayoutW(id.as_ptr(), KLF_ACTIVATE);
            assert!(!layout.is_null(), "no keyboard layout: {}", std::io::Error::last_os_error());
            PostMessageW(window as HWND, WM_INPUTLANGCHANGEREQUEST, 0, layout as LPARAM);
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }

    /// Key presses and releases by virtual key, with the scan code the
    /// layout gives each: what a keyboard sends. Right Alt is an extended
    /// key — AltGr on a layout that has one.
    pub fn send_virtual_keys(keys: &[(u16, bool)]) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC,
            MapVirtualKeyW, SendInput, VK_RMENU,
        };
        let inputs: Vec<INPUT> = keys
            .iter()
            .map(|&(key, down)| {
                // SAFETY: a plain lookup.
                let scan = unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) } as u16;
                let mut flags = if down { 0 } else { KEYEVENTF_KEYUP };
                if key == VK_RMENU {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT { wVk: key, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
                    },
                }
            })
            .collect();
        // SAFETY: inputs of the size given.
        unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    /// Lets process `pid` bring a window of its own to the front.
    pub fn allow_foreground(pid: u32) {
        // SAFETY: a plain call.
        let allowed = unsafe { AllowSetForegroundWindow(pid) };
        assert_ne!(allowed, 0, "could not let {pid} come to the front: {}", std::io::Error::last_os_error());
    }

    /// What the shell sends the tray's window on a right click of its icon
    /// (`NOTIFYICON_VERSION_4`: the event in the low word).
    pub fn post_context_menu(window: isize) {
        // SAFETY: a message to a window of another process; nothing points
        // anywhere.
        unsafe { PostMessageW(window as HWND, WM_APP + 1, 0, WM_CONTEXTMENU as LPARAM) };
    }
}
