//! `cargo xtask mobile-live`: the phone's layer 3 (spec/mobile.md,
//! "Проверки"). Builds the APK through Gradle — which builds the core with
//! cargo-ndk and generates the bindings on the way — starts a headless
//! emulator on its own directories under `target/`, installs the APK and
//! runs the scenarios, reading the screen through `uiautomator dump` and
//! keeping a screenshot of every step as evidence.
//!
//! Everything comes from the dev shell: `gradle`, `emulator`, `avdmanager`
//! and `adb` are on the path there and nowhere else. The emulator's
//! serial is fixed, so a second `adb` on the machine cannot be mistaken
//! for it.

mod daemon;

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode, Stdio},
    time::{Duration, Instant},
};

use molf_proto::PairingClosedReason;

use self::daemon::Daemon;

/// The system image the flake composes (flake.nix, `android`).
const SYSTEM_IMAGE: &str = "system-images;android-36;google_apis;x86_64";
const AVD: &str = "molf";
/// An even port between 5554 and 5682, as the emulator requires; away
/// from the default so a person's own emulator keeps its serial.
const PORT: u16 = 5680;
const BOOT_WAIT: Duration = Duration::from_secs(300);
const SCREEN_WAIT: Duration = Duration::from_secs(60);

pub fn run(args: &[String]) -> ExitCode {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = target_dir(&workspace).join("mobile-live");
    if let Err(error) = std::fs::create_dir_all(&out) {
        eprintln!("cargo xtask mobile-live: cannot create {}: {error}", out.display());
        return ExitCode::FAILURE;
    }
    let scenarios: Vec<&str> = if args.is_empty() {
        vec!["computers", "sessions", "terminal", "manage", "background", "voice"]
    } else {
        args.iter().map(String::as_str).collect()
    };

    eprintln!("==> building the APK");
    let built = Command::new("gradle")
        .current_dir(workspace.join("android"))
        .args(["--console=plain", "-q", ":app:assembleDebug"])
        .status();
    if !built.is_ok_and(|status| status.success()) {
        eprintln!("cargo xtask mobile-live: the APK did not build");
        return ExitCode::FAILURE;
    }
    let apk = workspace.join("android/app/build/outputs/apk/debug/app-debug.apk");

    let emulator = match Emulator::start(&out) {
        Ok(emulator) => emulator,
        Err(error) => {
            eprintln!("cargo xtask mobile-live: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = (|| -> Result<(), String> {
        emulator.wait_for_boot()?;
        eprintln!("==> installing {}", apk.display());
        emulator.adb(&["install", "-r", "-t", &apk.to_string_lossy()])?;
        *emulator.apk.lock().unwrap() = Some(apk.clone());
        for scenario in &scenarios {
            eprintln!("==> scenario {scenario}");
            match *scenario {
                "computers" => computers(&emulator, &out)?,
                "sessions" => sessions(&emulator, &out, &workspace)?,
                "terminal" => terminal(&emulator, &out, &workspace)?,
                "manage" => manage(&emulator, &out, &workspace)?,
                "background" => background(&emulator, &out, &workspace)?,
                "voice" => voice(&emulator, &out, &workspace)?,
                "select" => select(&emulator, &out, &workspace)?,
                other => return Err(format!("unknown scenario {other}")),
            }
        }
        Ok(())
    })();
    if result.is_err() {
        // What was on screen when it went wrong, for the evidence.
        let _ = emulator.screenshot(&out.join("failure.png"));
        if let Ok(dump) = emulator.ui_dump() {
            let _ = std::fs::write(out.join("failure-ui.xml"), dump);
        }
        if let Ok(log) = emulator.adb_output(&[
            "logcat",
            "-d",
            // The crash buffer and the native tags too: an app that dies of
            // a signal or an abort says so only there.
            "-b",
            "main,system,crash",
            "-v",
            "time",
            "molf:*",
            "AndroidRuntime:E",
            "ActivityManager:I",
            "libc:*",
            "DEBUG:*",
            "*:S",
        ]) {
            let _ = std::fs::write(out.join("failure-logcat.txt"), log);
        }
        if let Ok(list) = emulator.notifications() {
            let _ = std::fs::write(out.join("failure-notifications.txt"), list);
        }
        if let Ok(package) = emulator.adb_output(&["shell", "dumpsys", "package", "molf.app"]) {
            let _ = std::fs::write(out.join("failure-package.txt"), package);
        }
    }
    emulator.stop();
    match result {
        Ok(()) => {
            eprintln!("==> ok; the evidence is in {}", out.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("cargo xtask mobile-live: {error}; the evidence is in {}", out.display());
            ExitCode::FAILURE
        }
    }
}

/// With nothing paired yet the app opens on its first-launch screen.
fn computers(emulator: &Emulator, out: &Path) -> Result<(), String> {
    emulator.fresh_install()?;
    emulator.adb(&["shell", "am", "start", "-W", "-n", "molf.app/.MainActivity"])?;
    emulator.wait_for_text("Connect your computer")?;
    emulator.screenshot(&out.join("computers.png"))?;
    Ok(())
}

/// MB-2: a real daemon, pairing by the link (the QR's contents by `adb`),
/// the list as the window sees it, a second link of the same daemon, a
/// `cd` that renames a row, and a daemon restarted under the phone.
fn sessions(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let daemon = Daemon::start(workspace, out)?;
    // Pairing: the link, with the daemon's loopback seen from the emulator.
    let desk = pair_fresh(emulator, &daemon)?;
    if desk.devices()? != 1 {
        return Err("one pairing, one device expected".into());
    }

    // The list follows the window.
    let folder = daemon.folder();
    let alpha = desk.spawn(&folder, Some("alpha"))?;
    let _beta = desk.spawn(&folder, Some("beta"))?;
    emulator.wait_for_text("alpha")?;
    emulator.wait_for_text("beta")?;
    emulator.screenshot(&out.join("sessions.png"))?;

    // A second link of the same daemon: addresses refreshed, no new device.
    let again = desk.open_pairing()?.replace("127.0.0.1", "10.0.2.2");
    emulator.open_link(&again)?;
    std::thread::sleep(Duration::from_secs(3));
    if desk.devices()? != 1 {
        return Err("the second link paired the phone twice".into());
    }
    emulator.wait_for_text("alpha")?;

    // `cd` in a session without a name of its own renames its row.
    let plain = desk.spawn(&folder, None)?;
    emulator.wait_for_text(&plain.name)?;
    desk.type_line(&plain, "cd /tmp")?;
    emulator.wait_for_text("tmp")?;
    let _ = alpha;

    // The daemon restarted: the phone is back on its own, with the new
    // run's list — sessions do not outlive their daemon (D216), so the
    // rows it showed while the line was down go.
    daemon.stop()?;
    let daemon = Daemon::start_again(daemon)?;
    let desk = daemon.connect()?;
    desk.subscribe()?;
    emulator.wait_for_no_text("beta")?;
    desk.spawn(&folder, Some("alpha"))?;
    emulator.wait_for_text("alpha")?;
    emulator.screenshot(&out.join("sessions-restored.png"))?;

    // A second computer (D149): pairing it makes it current; the bar's
    // name drops the list of computers, a pick there switches back, and
    // the app started anew opens on the one picked last.
    // Called "second" in its own daemon.json: the name a computer gives
    // itself is the one shown (D218), and two on one machine would
    // otherwise both be its host's.
    let second = Daemon::start_named(workspace, out, "second")?;
    let other = second.connect()?;
    other.subscribe()?;
    let link = other.open_pairing()?.replace("127.0.0.1", "10.0.2.2");
    emulator.open_link(&link)?;
    other.wait_for_pairing(PairingClosedReason::Paired)?;
    other.spawn(&second.folder(), Some("gamma"))?;
    emulator.wait_for_text("gamma")?;
    emulator.wait_for_no_text("alpha")?;
    emulator.tap_tag("switch-computer")?;
    emulator.wait_for_tag("computers")?;
    emulator.screenshot(&out.join("computers.png"))?;
    let first_name = desk_name(emulator)?;
    emulator.tap_text(&first_name)?;
    emulator.wait_for_text("alpha")?;
    emulator.adb(&["shell", "am", "force-stop", "molf.app"])?;
    emulator.adb(&["shell", "am", "start", "-W", "-n", "molf.app/.MainActivity"])?;
    emulator.wait_for_text("alpha")?;
    emulator.wait_for_no_text("gamma")?;
    other.close();
    second.stop()?;

    desk.close();
    daemon.stop()?;
    Ok(())
}

/// The name of the first computer as the list of computers shows it —
/// the machine's host name, whatever this one is called.
fn desk_name(emulator: &Emulator) -> Result<String, String> {
    let name = molf_platform::host::name().to_string();
    emulator.wait_for_text(&name)?;
    Ok(name)
}

/// Pairs a fresh app with `daemon` and returns the desk's client. The
/// permissions a person would grant at the prompts are granted here
/// beforehand: a system dialog over the app is not a screen to read.
fn pair_fresh(emulator: &Emulator, daemon: &Daemon) -> Result<daemon::Desk, String> {
    let desk = daemon.connect()?;
    desk.subscribe()?;
    let link = desk.open_pairing()?.replace("127.0.0.1", "10.0.2.2");
    emulator.fresh_install()?;
    emulator.grant_permissions()?;
    emulator.open_link(&link)?;
    desk.wait_for_pairing(PairingClosedReason::Paired)?;
    // Should the system still ask, answer as a person would.
    emulator.wait_for_text_allowing("No sessions")?;
    Ok(desk)
}

/// MB-3: the terminal on the phone — the screen, typing from both sides
/// with the size following whoever typed last, rotation, the rows of
/// keys from daemon.json changing live, and `cat -v` reading the rows.
fn terminal(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let daemon = Daemon::start(workspace, out)?;
    let desk = pair_fresh(emulator, &daemon)?;
    let folder = daemon.folder();
    let term = desk.spawn(&folder, Some("term"))?;
    emulator.wait_for_text("term")?;
    emulator.tap_text("term")?;
    emulator.wait_for_tag("TerminalView")?;
    // No `voice.enabled` in this daemon's json: no microphone key (V8).
    emulator.wait_for_tag("text-line-key")?;
    if emulator.has_tag("mic")? {
        return Err("the microphone key is there with voice off".into());
    }

    // The phone's showing sets the size; the desk's key takes it back.
    desk.attach(&term)?;
    desk.type_line(&term, "echo hello-from-desk")?;
    emulator.wait_for_text("hello-from-desk")?;
    emulator.tap_tag("TerminalView")?;
    emulator.type_text("echo hi-from-phone")?;
    emulator.key(66)?;
    emulator.wait_for_text("hi-from-phone")?;
    let phone_size = desk.size_of(&term)?;
    if phone_size == (80, 24) {
        return Err("the phone's key did not take the size".into());
    }
    emulator.screenshot(&out.join("terminal.png"))?;
    desk.type_line(&term, "echo desk-again")?;
    emulator.wait_for_text("desk-again")?;
    desk.wait_for_size(&term, (80, 24))?;
    emulator.type_text("echo phone-again")?;
    emulator.key(66)?;
    emulator.wait_for_text("phone-again")?;
    desk.wait_for_size(&term, phone_size)?;

    // Rotation: a wider showing, and a Resize with it.
    emulator.rotate(true)?;
    let wider = desk.wait_until_size(&term, |(cols, _)| cols > phone_size.0)?;
    // The turn animates; the picture is taken once it has settled.
    std::thread::sleep(Duration::from_secs(2));
    emulator.screenshot(&out.join("terminal-landscape.png"))?;
    emulator.rotate(false)?;
    // Portrait again, and the keyboard may be gone with the turn: the
    // width is the phone's, the height whatever the keyboard leaves.
    desk.wait_until_size(&term, |(cols, _)| cols == phone_size.0)?;
    let _ = wider;
    emulator.tap_tag("TerminalView")?;

    // The rows come from daemon.json, live.
    daemon.set_extra_keys(r#"[["F1", "F2", { "key": "-", "popup": "|" }], ["TAB"]]"#)?;
    emulator.wait_for_text("F1")?;
    daemon.set_extra_keys("")?;
    emulator.wait_for_text("PGUP")?;

    // `cat -v` shows what the rows send: ESC is ^[, ↑ is ^[[A, CTRL+c ends it.
    emulator.type_text("cat -v")?;
    emulator.key(66)?;
    std::thread::sleep(Duration::from_secs(1));
    emulator.tap_text("ESC")?;
    emulator.wait_for_text("^[")?;
    emulator.tap_text("↑")?;
    emulator.wait_for_text("^[[A")?;
    emulator.tap_text("CTRL")?;
    emulator.type_text("c")?;
    emulator.type_text("echo after-cat")?;
    emulator.key(66)?;
    emulator.wait_for_text("after-cat")?;

    // Programs that redraw: a long print and a full-screen one. A swipe
    // down the print shows older rows: the last one leaves the screen.
    emulator.type_text("seq 1 200000")?;
    emulator.key(66)?;
    emulator.wait_for_text("200000")?;
    emulator.swipe_tag("TerminalView", 600)?;
    emulator.wait_for_no_text("200000")?;
    emulator.screenshot(&out.join("terminal-scrolled.png"))?;
    emulator.type_text("top")?;
    emulator.key(66)?;
    // The second line, from its start: the first is cut at the phone's
    // width, and "load average" fell off it once the uptime grew to days.
    emulator.wait_for_text("Tasks:")?;
    emulator.screenshot(&out.join("terminal-top.png"))?;
    emulator.type_text("q")?;
    std::thread::sleep(Duration::from_secs(1));

    // A program with the mouse (D107): the swipe is its wheel — `cat -v`
    // shows the SGR reports, wheel up is button 64 — and CTRL+c ends it.
    desk.type_line(&term, "printf '\\033[?1000h\\033[?1006h'; cat -v")?;
    std::thread::sleep(Duration::from_secs(1));
    emulator.swipe_tag("TerminalView", 300)?;
    // As the dump writes `<`.
    emulator.wait_for_text("^[[&lt;64;")?;
    emulator.tap_tag("TerminalView")?;
    emulator.tap_text("CTRL")?;
    emulator.type_text("c")?;
    // The desk types over its own connection: before `^C` is through, the
    // terminal would throw its line away with the rest of the waiting input.
    emulator.wait_for_text("^C")?;
    desk.type_line(&term, "printf '\\033[?1000l'; echo after-cat-v")?;
    emulator.wait_for_text("after-cat-v")?;

    // The text line: one paste, then Enter.
    emulator.tap_tag("text-line-key")?;
    emulator.wait_for_tag("text-line")?;
    emulator.tap_tag("text-line")?;
    emulator.type_text("echo from-the-line")?;
    emulator.key(66)?;
    emulator.wait_for_text("from-the-line")?;

    // The shell ends on CTRL+d: the daemon drops the session (DM10) and
    // the phone is back on the list, with no row for it.
    emulator.tap_tag("TerminalView")?;
    emulator.tap_text("CTRL")?;
    emulator.type_text("d")?;
    desk.wait_for_sessions("the shell gone", |list| list.is_empty())?;
    emulator.wait_for_tag("sessions")?;
    emulator.screenshot(&out.join("terminal-ended.png"))?;

    desk.close();
    daemon.stop()?;
    Ok(())
}

/// T5 on the phone: a long press takes a word and, held, grows by words
/// over a line the terminal wrapped; Copy puts the line whole in the
/// clipboard and Paste brings it back — `wc` counts what arrived. A handle
/// held at the top edge scrolls the history on until it is let go.
fn select(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let daemon = Daemon::start(workspace, out)?;
    let desk = pair_fresh(emulator, &daemon)?;
    let term = desk.spawn(&daemon.folder(), Some("term"))?;
    emulator.wait_for_text("term")?;
    emulator.tap_text("term")?;
    emulator.wait_for_tag("TerminalView")?;
    emulator.tap_tag("TerminalView")?;
    emulator.type_text("clear")?;
    emulator.key(66)?;
    let (cols, _) = desk.wait_until_size(&term, |(cols, _)| cols != 80)?;

    // Wider than the screen by eleven: one line on two rows. Typed through
    // `adb shell input`, whose shell on the device reads quotes, pipes and
    // `<`: nothing here needs them unescaped.
    let width = usize::from(cols);
    emulator.type_text(&format!("seq -f first-%0{width}g-last 7 7"))?;
    emulator.key(66)?;
    emulator.wait_for_text("first-000")?;
    let screen = emulator.terminal()?;
    let (row, col) = screen.find("first-000").ok_or("the line is not on screen")?;
    let total = 6 + width + 5;
    // Away from the left edge: there a finger that moves at once is the
    // system's back gesture, and `input motionevent` gives every event a
    // new time of its own, so the long press never looks held to it.
    let (x, y) = screen.cell(col + 8, row);
    let (x2, y2) = screen.cell(total - width - 1, row + 1);
    emulator.motion("DOWN", x, y)?;
    std::thread::sleep(Duration::from_millis(1000));
    for step in 1..=6 {
        emulator.motion("MOVE", x + (x2 - x) * step / 6, y + (y2 - y) * step / 6)?;
        std::thread::sleep(Duration::from_millis(120));
    }
    emulator.screenshot(&out.join("select-growing.png"))?;
    emulator.motion("UP", x2, y2)?;
    if let Ok(log) = emulator.adb_output(&["logcat", "-d", "-v", "time"]) {
        let _ = std::fs::write(out.join("select-logcat.txt"), log);
    }
    emulator.screenshot(&out.join("select-line.png"))?;
    emulator.tap_text_in_any_window("Copy")?;

    // Pasted back from the menu, over a blank cell below: the line comes
    // back whole — no break where the terminal wrapped it.
    emulator.type_text("echo -n ")?;
    let (bx, by) = screen.cell(width / 2, screen.rows - 2);
    emulator.paste_at(bx, by)?;
    emulator.type_text(" \\| wc -c")?;
    emulator.key(66)?;
    emulator.wait_for_terminal_line(&total.to_string())?;

    // History: a handle held at the top edge carries the selection up
    // through rows the phone never held.
    // After punctuation, so that the word starts off the left edge, where
    // its handle leans the usual way.
    emulator.type_text("clear\\; seq -f ::::::n%g 1 300")?;
    emulator.key(66)?;
    emulator.wait_for_text("n300")?;
    let screen = emulator.terminal()?;
    let (row, col) = screen.find("n300").ok_or("n300 is not on screen")?;
    let (x, y) = screen.cell(col + 1, row);
    emulator.long_press(x, y)?;
    // The start handle hangs under the start of the word, leaning left.
    let (hx, hy) = screen.handle(col, row, false);
    std::thread::sleep(Duration::from_millis(500));
    emulator.motion("DOWN", hx, hy)?;
    for step in 1..=8 {
        emulator.motion("MOVE", hx, hy - (hy - screen.top) * step / 8)?;
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(2500));
    emulator.screenshot(&out.join("select-edge.png"))?;
    if let Ok(log) = emulator.adb_output(&["logcat", "-d", "-v", "time"]) {
        let _ = std::fs::write(out.join("select-logcat.txt"), log);
    }
    emulator.motion("UP", hx, screen.top)?;
    emulator.tap_text_in_any_window("Copy")?;
    emulator.type_text("wc -l \\<\\<E")?;
    emulator.key(66)?;
    let (bx, by) = screen.cell(width / 2, screen.rows - 1);
    emulator.paste_at(bx, by)?;
    // The paste reaches the shell through the core after the clipboard is
    // read; Enter typed before it ends the heredoc's line too early.
    emulator.wait_for_last_line("::::::n300")?;
    emulator.key(66)?;
    emulator.type_text("E")?;
    emulator.key(66)?;
    let counted = emulator.terminal_number_after("E")?;
    if counted < screen.rows * 2 {
        return Err(format!("the edge scrolled only {counted} rows"));
    }

    desk.close();
    daemon.stop()?;
    Ok(())
}

/// The terminal as uiautomator shows it: its bounds, its rows (the view's
/// description), and its cell in pixels from the app's log.
pub struct TerminalOnScreen {
    pub left: i32,
    pub top: i32,
    pub rows: usize,
    lines: Vec<String>,
    cell: (f32, f32),
    density: f32,
}

impl TerminalOnScreen {
    /// The row and column where `needle` starts, in the viewport.
    pub fn find(&self, needle: &str) -> Option<(usize, usize)> {
        self.lines
            .iter()
            .enumerate()
            .find_map(|(row, line)| line.find(needle).map(|col| (row, line[..col].chars().count())))
    }

    /// The middle of a cell.
    pub fn cell(&self, col: usize, row: usize) -> (i32, i32) {
        (self.left + ((col as f32 + 0.5) * self.cell.0) as i32, self.top + ((row as f32 + 0.5) * self.cell.1) as i32)
    }

    /// Where to take a handle: under the cell's bottom edge, on the side
    /// its drop leans to.
    pub fn handle(&self, col: usize, row: usize, end: bool) -> (i32, i32) {
        let x = self.left as f32 + (col + usize::from(end)) as f32 * self.cell.0;
        let lean = 7.0 * self.density;
        (
            (if end { x + lean } else { x - lean }) as i32,
            (self.top as f32 + (row + 1) as f32 * self.cell.1 + 12.0 * self.density) as i32,
        )
    }
}

/// MB-4: a session started on the phone shows up in the window; rename,
/// pin and reset name from the actions sheet; Stop asks when an agent
/// lives in the session — the stand-in `claude` of the live tests — and
/// goes without a question otherwise.
fn manage(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let fake_bin = workspace.join("crates/live/fixtures/fake-bin");
    let path = format!("{}:{}", fake_bin.display(), std::env::var("PATH").unwrap_or_default());
    let gates = out.join(format!("gates-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&gates);
    std::fs::create_dir_all(&gates).map_err(|e| e.to_string())?;
    let env = vec![("PATH".to_string(), path), ("FAKE_AGENT_GATE".to_string(), gates.to_string_lossy().into_owned())];
    let daemon = Daemon::start_with(workspace, out, env)?;
    let desk = pair_fresh(emulator, &daemon)?;

    // "+" on the phone: a shell in the daemon's home, open at once.
    emulator.tap_tag("new-session")?;
    let sessions = desk.wait_for_sessions("one session from the phone", |list| list.len() == 1)?;
    let home = std::fs::canonicalize(std::env::var("HOME").map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if sessions[0].cwd.as_path() != home {
        return Err(format!("the new session is in {:?}, not in the home", sessions[0].cwd.display()));
    }
    emulator.wait_for_tag("TerminalView")?;
    let name = sessions[0].name.clone();
    emulator.key(4)?; // back
    emulator.wait_for_text(&name)?;

    // Rename from the row's ⋮: the field holds the name; typing appends.
    emulator.tap_row_menu(&name)?;
    emulator.wait_for_tag("action-rename")?;
    emulator.screenshot(&out.join("session-actions.png"))?;
    emulator.tap_tag("action-rename")?;
    emulator.tap_tag("rename-field")?;
    emulator.key(123)?; // move to the end
    emulator.type_text("-renamed")?;
    emulator.tap_tag("rename-ok")?;
    let renamed = format!("{name}-renamed");
    desk.wait_for_sessions("the phone's name", |list| {
        list.iter().any(|s| s.user_name.as_deref() == Some(renamed.as_str()))
    })?;
    emulator.wait_for_text(&renamed)?;

    // Pin, then the automatic name back.
    emulator.tap_row_menu(&renamed)?;
    emulator.tap_tag("action-pin")?;
    desk.wait_for_sessions("pinned", |list| list[0].pinned)?;
    emulator.wait_for_text("Pinned")?;
    emulator.tap_row_menu(&renamed)?;
    emulator.tap_tag("action-reset-name")?;
    desk.wait_for_sessions("the automatic name", |list| list[0].user_name.is_none())?;
    emulator.wait_for_text(&name)?;

    // An agent in the session: Stop asks, Cancel keeps, Stop ends.
    let session = desk.sessions()?.remove(0);
    desk.type_line(&session, "claude")?;
    desk.wait_for_sessions("the agent at work", |list| list.iter().any(|s| s.agent.is_some()))?;
    emulator.wait_for_text("fix the tests")?;
    emulator.tap_row_menu("fix the tests")?;
    emulator.tap_tag("action-stop")?;
    emulator.wait_for_tag("stop-cancel")?;
    emulator.screenshot(&out.join("stop-question.png"))?;
    emulator.tap_tag("stop-cancel")?;
    std::thread::sleep(Duration::from_secs(1));
    if desk.sessions()?.len() != 1 {
        return Err("Cancel ended the session".into());
    }
    emulator.tap_row_menu("fix the tests")?;
    emulator.tap_tag("action-stop")?;
    emulator.tap_tag("stop-ok")?;
    desk.wait_for_sessions("the session gone", |list| list.is_empty())?;
    emulator.wait_for_text("No sessions")?;

    // A shell without an agent goes without a question.
    emulator.tap_tag("new-session")?;
    let plain = desk.wait_for_sessions("a second session", |list| list.len() == 1)?.remove(0);
    emulator.wait_for_tag("TerminalView")?;
    emulator.tap_tag("session-actions")?;
    emulator.tap_tag("action-stop")?;
    desk.wait_for_sessions("the shell gone", |list| list.is_empty())?;
    let _ = plain;

    // Two shells with names of their own — two rows called after the same
    // home folder are one row to a finder — and the first, pinned, is
    // held and carried below the second: it lands last, and loose (S3,
    // D115, D149).
    let first = desk.spawn(&daemon.folder(), Some("alpha"))?;
    let second = desk.spawn(&daemon.folder(), Some("beta"))?;
    emulator.wait_for_text("beta")?;
    emulator.tap_row_menu("alpha")?;
    emulator.tap_tag("action-pin")?;
    desk.wait_for_sessions("alpha pinned", |list| list[0].id == first.id && list[0].pinned)?;
    emulator.wait_for_text("Pinned")?;
    emulator.drag_row("alpha", "beta", &out.join("session-held.png"))?;
    // The daemon keeps the flag, in creation order (D233); where the row
    // stands is the phone's, read off its screen.
    desk.wait_for_sessions("the first loose", |list| {
        list.len() == 2 && list.iter().any(|s| s.id == first.id && !s.pinned)
    })?;
    emulator.wait_for_no_text("Pinned")?;
    let (_, above) = emulator.find("beta", false)?;
    let (_, below) = emulator.find("alpha", false)?;
    if below <= above {
        return Err(format!("the first is not below the second on the phone: {below} vs {above}"));
    }
    let _ = &second;
    emulator.screenshot(&out.join("sessions-reordered.png"))?;
    // The row let go opened nothing.
    if emulator.has_tag("TerminalView")? {
        return Err("the dropped row opened its session".into());
    }

    desk.close();
    daemon.stop()?;
    Ok(())
}

/// MB-5: out of sight the showings are detached and, thirty seconds on,
/// the connection is gone; back in front the screen is whole again; a
/// change of network remakes the connection; an agent that waits is a
/// notification, taken back once the session is looked at.
fn background(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let fake_bin = workspace.join("crates/live/fixtures/fake-bin");
    let path = format!("{}:{}", fake_bin.display(), std::env::var("PATH").unwrap_or_default());
    let gates = out.join(format!("gates-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&gates);
    std::fs::create_dir_all(&gates).map_err(|e| e.to_string())?;
    let env = vec![("PATH".to_string(), path), ("FAKE_AGENT_GATE".to_string(), gates.to_string_lossy().into_owned())];
    let daemon = Daemon::start_with(workspace, out, env)?;
    let desk = pair_fresh(emulator, &daemon)?;
    let folder = daemon.folder();
    let term = desk.spawn(&folder, Some("term"))?;
    emulator.wait_for_text("term")?;
    emulator.tap_text("term")?;
    emulator.wait_for_tag("TerminalView")?;
    desk.type_line(&term, "echo before-home")?;
    emulator.wait_for_text("before-home")?;

    // Home: detached now. The connection is kept for the grace unless
    // Android aborts it first — this emulator does, five seconds in —
    // and either way it is gone by the end of the grace and not remade
    // while out of sight.
    let connected_before = daemon.log_count("phone connected")?;
    emulator.key(3)?;
    daemon.wait_for_log("phone detached", 1)?;
    std::thread::sleep(Duration::from_secs(35));
    daemon.wait_for_log("phone disconnected", 1)?;
    if daemon.log_count("phone connected")? != connected_before {
        return Err("the phone reconnected in the background".into());
    }

    // Back: a new connection, the showing attached again and whole.
    desk.type_line(&term, "echo while-away")?;
    emulator.adb(&["shell", "am", "start", "-W", "-n", "molf.app/.MainActivity"])?;
    daemon.wait_for_log("phone connected", connected_before + 1)?;
    emulator.wait_for_text("while-away")?;
    emulator.screenshot(&out.join("background-return.png"))?;

    // A change of network: the connection is made anew at once.
    let connected = daemon.log_count("phone connected")?;
    emulator.adb(&["shell", "svc", "wifi", "disable"])?;
    std::thread::sleep(Duration::from_secs(3));
    emulator.adb(&["shell", "svc", "wifi", "enable"])?;
    daemon.wait_for_log("phone connected", connected + 1)?;
    desk.type_line(&term, "echo after-network")?;
    emulator.wait_for_text("after-network")?;

    // An agent that waits: a notification with the session's name — the
    // person's, "term", which the prompt does not replace (S4); seen, it
    // is taken back.
    emulator.back_until("Sessions")?; // the list: the session is out of sight
    desk.type_line(&term, "claude")?;
    desk.wait_for_sessions("the agent at work", |list| list.iter().any(|s| s.agent.is_some()))?;
    std::fs::write(gates.join("1"), "").map_err(|e| e.to_string())?;
    desk.wait_for_sessions("the agent waiting", |list| {
        list.iter().any(|s| s.agent.as_ref().is_some_and(|a| a.state == molf_proto::AgentState::Waiting))
    })?;
    emulator.wait_for_notification("android.title=String (term)")?;
    emulator.screenshot(&out.join("background-notification.png"))?;
    emulator.tap_text("term")?;
    emulator.wait_for_tag("TerminalView")?;
    desk.wait_for_sessions("seen", |list| list.iter().any(|s| s.agent.as_ref().is_some_and(|a| a.seen)))?;
    emulator.wait_for_no_notification("android.title=String (term)")?;
    for gate in ["2", "3", "4"] {
        std::fs::write(gates.join(gate), "").map_err(|e| e.to_string())?;
    }
    desk.close();
    daemon.stop()?;
    Ok(())
}

/// MB-6: the recording from a file in place of the microphone, the
/// daemon's real speech service, and the sentence in the terminal. Without
/// `GEMINI_API_KEY` in the environment the scenario says so and passes, as
/// the desktop's live voice test does: a request spends the owner's quota.
fn voice(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let Ok(key) = std::env::var("GEMINI_API_KEY") else {
        eprintln!("==> voice: skipped, GEMINI_API_KEY is not set");
        return Ok(());
    };
    let daemon = Daemon::start_with(workspace, out, vec![("GEMINI_API_KEY".to_string(), key)])?;
    // On after the start (V8): the phone hears of it live, below.
    daemon.set_voice(true)?;
    let desk = pair_fresh(emulator, &daemon)?;
    // The fixture where the debug recorder looks, through the app's own user.
    let fixture = workspace.join("crates/live/fixtures/birch-canoe.raw");
    emulator.adb(&["push", &fixture.to_string_lossy(), "/data/local/tmp/dictation.raw"])?;
    emulator.adb(&["shell", "run-as molf.app sh -c 'cp /data/local/tmp/dictation.raw files/dictation.raw'"])?;

    let folder = daemon.folder();
    let term = desk.spawn(&folder, Some("dictate"))?;
    emulator.wait_for_text("dictate")?;
    emulator.tap_text("dictate")?;
    emulator.wait_for_tag("TerminalView")?;
    emulator.tap_tag("mic")?;
    emulator.wait_for_tag("recording")?;
    std::thread::sleep(Duration::from_secs(4));
    emulator.screenshot(&out.join("voice-recording.png"))?;
    emulator.tap_tag("mic")?;
    emulator.wait_for_text("Transcribing…").ok();
    emulator.wait_for_text_within("birch canoe", Duration::from_secs(90))?;
    emulator.screenshot(&out.join("voice-done.png"))?;
    let _ = term;
    desk.close();
    daemon.stop()?;
    Ok(())
}

fn target_dir(workspace: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
        Some(dir) if dir.is_relative() => workspace.join(dir),
        Some(dir) => dir,
        None => workspace.join("target"),
    }
}

/// The centre of the node in `dump` whose text or description is
/// `needle`, or — `by_tag` — whose resource id (a Compose test tag) or
/// class name ends with it.
fn locate(dump: &str, needle: &str, by_tag: bool) -> Option<(i32, i32)> {
    for node in dump.split("<node ") {
        let attr = |name: &str| {
            node.split(&format!(" {name}=\"")).nth(1).and_then(|rest| rest.split('"').next()).unwrap_or("")
        };
        // uiautomator names a custom view `android.view.View`; the
        // terminal is the child of Compose's holder of it.
        let matches = if by_tag {
            attr("resource-id") == needle
                || attr("resource-id").ends_with(&format!("/{needle}"))
                || (needle == "TerminalView" && attr("class").ends_with(".ViewFactoryHolder"))
        } else {
            attr("text") == needle || attr("content-desc") == needle
        };
        if !matches {
            continue;
        }
        let numbers: Vec<i32> = attr("bounds")
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        if let [x1, y1, x2, y2] = numbers[..] {
            return Some(((x1 + x2) / 2, (y1 + y2) / 2));
        }
    }
    None
}

/// The middle of every node tagged `tag`, in the order of the tree.
fn locate_all(dump: &str, tag: &str) -> Vec<(i32, i32)> {
    dump.split("<node ").filter_map(|node| locate(node, tag, true)).collect()
}

pub struct Emulator {
    process: Child,
    serial: String,
    home: PathBuf,
    /// The APK installed, for a fresh install between scenarios.
    apk: std::sync::Mutex<Option<PathBuf>>,
}

impl Emulator {
    /// A fresh emulator on its own AVD under `out`: nothing of the person's
    /// `~/.android` is read or written.
    fn start(out: &Path) -> Result<Self, String> {
        let home = out.join("android-home");
        let avd_home = home.join("avd");
        std::fs::create_dir_all(&avd_home).map_err(|e| e.to_string())?;
        if !avd_home.join(format!("{AVD}.avd")).is_dir() {
            eprintln!("==> creating the AVD");
            let created = Command::new("avdmanager")
                .env("ANDROID_USER_HOME", &home)
                .env("ANDROID_AVD_HOME", &avd_home)
                .args(["create", "avd", "--force", "--name", AVD, "--package", SYSTEM_IMAGE, "--device", "pixel_8"])
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .status()
                .map_err(|e| format!("avdmanager: {e}"))?;
            if !created.success() {
                return Err("avdmanager could not create the AVD".into());
            }
        }
        let log = std::fs::File::create(out.join("emulator.log")).map_err(|e| e.to_string())?;
        eprintln!("==> starting the emulator");
        let process = Command::new("emulator")
            .env("ANDROID_USER_HOME", &home)
            .env("ANDROID_AVD_HOME", &avd_home)
            .env("ANDROID_EMULATOR_HOME", &home)
            .args([
                "-avd",
                AVD,
                "-port",
                &PORT.to_string(),
                "-no-window",
                "-no-audio",
                "-no-boot-anim",
                "-no-snapshot",
                "-gpu",
                "swiftshader_indirect",
                "-no-metrics",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().map_err(|e| e.to_string())?))
            .stderr(Stdio::from(log))
            .spawn()
            .map_err(|e| format!("emulator: {e}"))?;
        Ok(Self { process, serial: format!("emulator-{PORT}"), home, apk: std::sync::Mutex::new(None) })
    }

    fn wait_for_boot(&self) -> Result<(), String> {
        eprintln!("==> waiting for the emulator to boot");
        let deadline = Instant::now() + BOOT_WAIT;
        while Instant::now() < deadline {
            if let Ok(value) = self.adb_output(&["shell", "getprop", "sys.boot_completed"])
                && value.trim() == "1"
            {
                // The launcher is what makes the boot usable; the property
                // comes a moment before it.
                std::thread::sleep(Duration::from_secs(2));
                // A screen that goes dark stops the activity, and with it
                // the core's connections: not what a scenario is about.
                let _ = self.adb(&["shell", "svc", "power", "stayon", "true"]);
                let _ = self.adb(&["shell", "settings", "put", "system", "screen_off_timeout", "1800000"]);
                let _ = self.adb(&["shell", "wm", "dismiss-keyguard"]);
                let _ = self.adb(&["logcat", "-c"]);
                return Ok(());
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        Err(format!("the emulator did not boot within {BOOT_WAIT:?}"))
    }

    pub fn adb(&self, args: &[&str]) -> Result<(), String> {
        let output = self.adb_output(args)?;
        if !output.is_empty() {
            eprintln!("{}", output.trim_end());
        }
        Ok(())
    }

    fn adb_output(&self, args: &[&str]) -> Result<String, String> {
        let output = Command::new("adb")
            .env("ANDROID_USER_HOME", &self.home)
            .args(["-s", &self.serial])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("adb: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "adb {} failed: {}{}",
                args.join(" "),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// A `molf://pair` link into the app, as a scanned code would open it.
    pub fn open_link(&self, link: &str) -> Result<(), String> {
        let command = format!("am start -W -a android.intent.action.VIEW -d '{link}' molf.app");
        self.adb(&["shell", &command])
    }

    /// The accessibility tree of what is on screen, as `uiautomator` dumps
    /// it: the words the interface shows, without OCR.
    pub fn ui_dump(&self) -> Result<String, String> {
        self.adb_output(&["shell", "uiautomator", "dump", "/sdcard/molf-ui.xml"])?;
        self.adb_output(&["shell", "cat", "/sdcard/molf-ui.xml"])
    }

    /// Every window on screen, not the app's alone: the floating text
    /// menu and the selection's handles are windows of their own.
    pub fn ui_dump_windows(&self) -> Result<String, String> {
        self.adb_output(&["shell", "uiautomator", "dump", "--windows", "/sdcard/molf-ui.xml"])?;
        self.adb_output(&["shell", "cat", "/sdcard/molf-ui.xml"])
    }

    /// Taps the text in whichever of the app's windows shows it. The app's
    /// only: the keyboard's window is in the dump too, and a key there may
    /// be called the same.
    pub fn tap_text_in_any_window(&self, text: &str) -> Result<(), String> {
        let deadline = Instant::now() + SCREEN_WAIT;
        let mut last = String::new();
        // A menu that has just appeared may still be moving into place:
        // tapped only where two looks in a row found it.
        let mut seen = None;
        while Instant::now() < deadline {
            match self.ui_dump_windows() {
                Ok(dump) => {
                    let found = dump
                        .split("<window ")
                        .filter(|window| window.contains("package=\"molf.app\""))
                        .find_map(|window| locate(window, text, false));
                    if let Some((x, y)) = found
                        && seen == found
                    {
                        return self.adb(&["shell", "input", "tap", &x.to_string(), &y.to_string()]);
                    }
                    seen = found;
                    last = dump;
                }
                Err(error) => last = error,
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("{text:?} is in no window: {last}"))
    }

    /// The centre of the node whose text or description is `needle`, or —
    /// `by_tag` — whose resource id (a Compose test tag) or class name
    /// ends with it.
    fn find(&self, needle: &str, by_tag: bool) -> Result<(i32, i32), String> {
        let deadline = Instant::now() + SCREEN_WAIT;
        while Instant::now() < deadline {
            if let Ok(dump) = self.ui_dump()
                && let Some(centre) = locate(&dump, needle, by_tag)
            {
                return Ok(centre);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("{needle:?} is not on screen"))
    }

    pub fn tap_text(&self, text: &str) -> Result<(), String> {
        let (x, y) = self.find(text, false)?;
        self.adb(&["shell", "input", "tap", &x.to_string(), &y.to_string()])
    }

    /// The app as never run: uninstalled and installed again. `pm clear`
    /// is not the same — after a first run, a notification permission
    /// granted over it was asked for all the same.
    pub fn fresh_install(&self) -> Result<(), String> {
        let apk = self.apk.lock().unwrap().clone().ok_or("no APK installed yet")?;
        let _ = self.adb(&["uninstall", "molf.app"]);
        self.adb(&["install", "-t", &apk.to_string_lossy()])
    }

    /// The runtime permissions a person would grant at the prompts,
    /// granted beforehand and checked: the clearing of a running app
    /// finishes after `pm clear` returns and takes a grant that landed
    /// too early with it.
    pub fn grant_permissions(&self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            for permission in ["POST_NOTIFICATIONS", "RECORD_AUDIO", "CAMERA"] {
                self.adb(&["shell", "pm", "grant", "molf.app", &format!("android.permission.{permission}")])?;
            }
            std::thread::sleep(Duration::from_millis(500));
            let state = self.adb_output(&["shell", "dumpsys", "package", "molf.app"])?;
            let granted = |name: &str| state.lines().any(|line| line.contains(name) && line.contains("granted=true"));
            if granted("POST_NOTIFICATIONS") && granted("RECORD_AUDIO") && granted("CAMERA") {
                eprintln!("==> permissions granted");
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err("the permissions did not stay granted".into());
            }
        }
    }

    /// Waits for `needle`, answering "Allow" to any permission prompt
    /// that comes up over the app meanwhile.
    pub fn wait_for_text_allowing(&self, needle: &str) -> Result<(), String> {
        let deadline = Instant::now() + SCREEN_WAIT;
        while Instant::now() < deadline {
            if let Ok(dump) = self.ui_dump() {
                if dump.contains("com.google.android.permissioncontroller") {
                    let _ = self.tap_text("Allow");
                } else if dump.contains(needle) {
                    return Ok(());
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("{needle:?} did not appear on screen"))
    }

    /// Back, once or twice — the keyboard takes the first one when it is
    /// open — until `text` is on screen.
    pub fn back_until(&self, text: &str) -> Result<(), String> {
        for _ in 0..3 {
            self.key(4)?;
            if self.wait_for_text_within(text, Duration::from_secs(3)).is_ok() {
                return Ok(());
            }
        }
        Err(format!("{text:?} did not come back on screen"))
    }

    /// The ⋮ of the row whose text is `text`: of all the rows' ⋮, the one
    /// on its line.
    pub fn tap_row_menu(&self, text: &str) -> Result<(), String> {
        let (_, y) = self.find(text, false)?;
        let dump = self.ui_dump()?;
        let (x, my) = locate_all(&dump, "session-more")
            .into_iter()
            .min_by_key(|(_, my)| (my - y).abs())
            .ok_or_else(|| format!("no ⋮ next to {text:?}"))?;
        self.adb(&["shell", "input", "tap", &x.to_string(), &my.to_string()])?;
        self.wait_for_tag("action-stop")
    }

    /// A finger held on the row `from` until it lifts, carried past the
    /// row `to` one event at a time — Compose sees moves only between
    /// frames — photographed on the way, and let go.
    pub fn drag_row(&self, from: &str, to: &str, shot: &Path) -> Result<(), String> {
        let (x, y1) = self.find(from, false)?;
        let (_, y2) = self.find(to, false)?;
        let x = x.to_string();
        self.adb(&["shell", "input", "motionevent", "DOWN", &x, &y1.to_string()])?;
        // Past the long-press timeout (400 ms by default), with room.
        std::thread::sleep(Duration::from_millis(1000));
        self.adb(&["shell", "input", "motionevent", "MOVE", &x, &(y1 + (y2 - y1) / 8).to_string()])?;
        self.screenshot(shot)?;
        for step in 1..=8 {
            let y = y1 + (y2 - y1) * step / 8;
            self.adb(&["shell", "input", "motionevent", "MOVE", &x, &y.to_string()])?;
            std::thread::sleep(Duration::from_millis(150));
        }
        // Past the row's middle by most of a row, so that the slot beyond
        // it is taken: while the row is carried the section it left opens
        // as a dashed slot, and the rows below stand lower than they did.
        let past = y2 + (y2 - y1) * 3 / 4;
        self.adb(&["shell", "input", "motionevent", "MOVE", &x, &past.to_string()])?;
        std::thread::sleep(Duration::from_millis(400));
        self.adb(&["shell", "input", "motionevent", "UP", &x, &past.to_string()])
    }

    pub fn motion(&self, action: &str, x: i32, y: i32) -> Result<(), String> {
        self.adb(&["shell", "input", "motionevent", action, &x.to_string(), &y.to_string()])
    }

    /// A finger held past the long-press timeout (400 ms by default).
    /// Paste from the menu a long press at (`x`, `y`) raises. Copy reads
    /// the text from the daemon off the main thread and only then fills
    /// the clipboard; until it has, the menu has no Paste — pressed again
    /// a moment later.
    pub fn paste_at(&self, x: i32, y: i32) -> Result<(), String> {
        let mut last = String::new();
        for _ in 0..5 {
            self.long_press(x, y)?;
            match self.tap_text_in_any_window("Paste") {
                Ok(()) => return Ok(()),
                Err(error) => last = error,
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Err(last)
    }

    pub fn long_press(&self, x: i32, y: i32) -> Result<(), String> {
        self.motion("DOWN", x, y)?;
        std::thread::sleep(Duration::from_millis(1000));
        self.motion("UP", x, y)
    }

    /// The terminal's node — the one whose description is the screen's
    /// rows — and the cell the app logged for it.
    pub fn terminal(&self) -> Result<TerminalOnScreen, String> {
        let dump = self.ui_dump()?;
        let node = dump
            .split("<node ")
            .find(|node| {
                node.contains("content-desc=\"")
                    && node
                        .split("content-desc=\"")
                        .nth(1)
                        .is_some_and(|d| d.split('"').next().unwrap_or("").contains("&#10;"))
            })
            .ok_or("no terminal in the tree")?;
        let attr = |name: &str| {
            node.split(&format!(" {name}=\"")).nth(1).and_then(|rest| rest.split('"').next()).unwrap_or("").to_string()
        };
        let numbers: Vec<i32> = attr("bounds")
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        let [left, top, _, _] = numbers[..] else { return Err("the terminal has no bounds".into()) };
        let lines: Vec<String> = attr("content-desc")
            .split("&#10;")
            .map(|line| {
                line.replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
            })
            .collect();
        let log = self.adb_output(&["logcat", "-d", "-s", "molf:I"])?;
        let line = log
            .lines()
            .rev()
            .find(|line| line.contains("terminal ") && line.contains(" cell "))
            .ok_or("the app logged no cell")?;
        let cell = line.rsplit(" cell ").next().unwrap_or("");
        let (w, h) = cell.split_once('x').ok_or("a cell without a size")?;
        let rows = line
            .split("terminal ")
            .nth(1)
            .and_then(|s| s.split(' ').next())
            .and_then(|s| s.split('x').nth(1))
            .and_then(|s| s.parse().ok())
            .ok_or("no rows")?;
        let density = self.adb_output(&["shell", "wm", "density"])?;
        let density: f32 = density.split_whitespace().last().and_then(|d| d.parse().ok()).unwrap_or(160.0) / 160.0;
        Ok(TerminalOnScreen {
            left,
            top,
            rows,
            lines,
            cell: (w.trim().parse().map_err(|_| "cell width")?, h.trim().parse().map_err(|_| "cell height")?),
            density,
        })
    }

    /// Waits for a row of the terminal that is exactly `text`.
    pub fn wait_for_terminal_line(&self, text: &str) -> Result<(), String> {
        let deadline = Instant::now() + SCREEN_WAIT;
        let mut last = Vec::new();
        while Instant::now() < deadline {
            if let Ok(screen) = self.terminal() {
                if screen.lines.iter().any(|line| line.trim() == text) {
                    return Ok(());
                }
                last = screen.lines;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("no row {text:?} in the terminal: {last:?}"))
    }

    /// Waits until the last row with anything on it ends with `text`: what
    /// was just typed or pasted is at the cursor.
    pub fn wait_for_last_line(&self, text: &str) -> Result<(), String> {
        let deadline = Instant::now() + SCREEN_WAIT;
        let mut last = Vec::new();
        while Instant::now() < deadline {
            if let Ok(screen) = self.terminal() {
                if screen
                    .lines
                    .iter()
                    .rev()
                    .find(|line| !line.trim().is_empty())
                    .is_some_and(|l| l.trim_end().ends_with(text))
                {
                    return Ok(());
                }
                last = screen.lines;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("the last row does not end with {text:?}: {last:?}"))
    }

    /// The number on the first row after the row that is `marker`.
    pub fn terminal_number_after(&self, marker: &str) -> Result<usize, String> {
        let deadline = Instant::now() + SCREEN_WAIT;
        let mut last = Vec::new();
        while Instant::now() < deadline {
            if let Ok(screen) = self.terminal() {
                let found = screen
                    .lines
                    .iter()
                    .skip_while(|line| !line.trim().ends_with(marker))
                    .skip(1)
                    .find_map(|line| line.trim().parse().ok());
                if let Some(number) = found {
                    return Ok(number);
                }
                last = screen.lines;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("no number after {marker:?}: {last:?}"))
    }

    /// Whether the tagged node is on screen now, in one look.
    pub fn has_tag(&self, tag: &str) -> Result<bool, String> {
        Ok(locate(&self.ui_dump()?, tag, true).is_some())
    }

    /// A finger down the middle of the tagged view by `dy` pixels,
    /// positive downwards.
    pub fn swipe_tag(&self, tag: &str, dy: i32) -> Result<(), String> {
        let (x, y) = self.find(tag, true)?;
        let (from, to) = (y - dy / 2, y + dy / 2);
        let x = x.to_string();
        self.adb(&["shell", "input", "swipe", &x, &from.to_string(), &x, &to.to_string(), "400"])
    }

    /// Compose test tags reach uiautomator as resource ids
    /// (`testTagsAsResourceId` in the app).
    pub fn tap_tag(&self, tag: &str) -> Result<(), String> {
        let (x, y) = self.find(tag, true)?;
        self.adb(&["shell", "input", "tap", &x.to_string(), &y.to_string()])
    }

    pub fn wait_for_tag(&self, tag: &str) -> Result<(), String> {
        self.find(tag, true).map(drop)
    }

    /// Typed through the keyboard's key events into whatever has focus.
    pub fn type_text(&self, text: &str) -> Result<(), String> {
        let escaped = text.replace(' ', "%s");
        self.adb(&["shell", "input", "text", &escaped])
    }

    pub fn key(&self, code: u32) -> Result<(), String> {
        self.adb(&["shell", "input", "keyevent", &code.to_string()])
    }

    pub fn rotate(&self, landscape: bool) -> Result<(), String> {
        self.adb(&["shell", "settings", "put", "system", "accelerometer_rotation", "0"])?;
        self.adb(&["shell", "settings", "put", "system", "user_rotation", if landscape { "1" } else { "0" }])
    }

    /// The notifications posted, as `dumpsys` lists them.
    fn notifications(&self) -> Result<String, String> {
        self.adb_output(&["shell", "dumpsys", "notification", "--noredact"])
    }

    pub fn wait_for_notification(&self, needle: &str) -> Result<(), String> {
        let deadline = Instant::now() + SCREEN_WAIT;
        while Instant::now() < deadline {
            if let Ok(list) = self.notifications()
                && list.contains("pkg=molf.app")
                && list.contains(needle)
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("no notification about {needle:?}"))
    }

    pub fn wait_for_no_notification(&self, needle: &str) -> Result<(), String> {
        let deadline = Instant::now() + SCREEN_WAIT;
        while Instant::now() < deadline {
            if let Ok(list) = self.notifications()
                && !(list.contains("pkg=molf.app") && list.contains(needle))
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("the notification about {needle:?} stayed"))
    }

    pub fn wait_for_text(&self, needle: &str) -> Result<(), String> {
        self.wait_for_text_within(needle, SCREEN_WAIT)
    }

    pub fn wait_for_no_text(&self, needle: &str) -> Result<(), String> {
        let deadline = Instant::now() + SCREEN_WAIT;
        while Instant::now() < deadline {
            if let Ok(dump) = self.ui_dump()
                && !dump.contains(needle)
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("{needle:?} did not leave the screen"))
    }

    pub fn wait_for_text_within(&self, needle: &str, wait: Duration) -> Result<(), String> {
        let deadline = Instant::now() + wait;
        let mut last = String::new();
        while Instant::now() < deadline {
            if let Ok(dump) = self.ui_dump() {
                if dump.contains(needle) {
                    return Ok(());
                }
                last = dump;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("{needle:?} did not appear on screen; last tree: {last}"))
    }

    pub fn screenshot(&self, path: &Path) -> Result<(), String> {
        let output = Command::new("adb")
            .env("ANDROID_USER_HOME", &self.home)
            .args(["-s", &self.serial, "exec-out", "screencap", "-p"])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("adb: {e}"))?;
        if !output.status.success() || output.stdout.is_empty() {
            return Err("screencap failed".into());
        }
        std::fs::write(path, &output.stdout).map_err(|e| e.to_string())?;
        eprintln!("==> screenshot {}", path.display());
        Ok(())
    }

    fn stop(mut self) {
        let _ = self.adb(&["emu", "kill"]);
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if matches!(self.process.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
