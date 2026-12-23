//! The emulator and what a scenario does with it: `adb`, the screen as
//! `uiautomator dump` reads it, taps, swipes and screenshots.

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// The system image the flake composes (nix/shell.nix, `android`).
const SYSTEM_IMAGE: &str = "system-images;android-37.0;google_apis;x86_64";
const AVD: &str = "molf";
/// An even port between 5554 and 5682, as the emulator requires; away
/// from the default so a person's own emulator keeps its serial.
const PORT: u16 = 5680;
const BOOT_WAIT: Duration = Duration::from_secs(300);
const SCREEN_WAIT: Duration = Duration::from_secs(60);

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

    /// The cell in the phone's pixels, as the app logged it.
    pub fn cell_size(&self) -> (f32, f32) {
        self.cell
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

/// The centre of the node in `dump` whose text or description is
/// `needle`, or — `by_tag` — whose resource id is it: a Compose test
/// tag, or the id of a view, after its package.
fn locate(dump: &str, needle: &str, by_tag: bool) -> Option<(i32, i32)> {
    for node in dump.split("<node ") {
        let attr = |name: &str| {
            node.split(&format!(" {name}=\"")).nth(1).and_then(|rest| rest.split('"').next()).unwrap_or("")
        };
        let matches = if by_tag {
            attr("resource-id") == needle || attr("resource-id").ends_with(&format!("/{needle}"))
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
    pub apk: std::sync::Mutex<Option<PathBuf>>,
}

impl Emulator {
    /// A fresh emulator on its own AVD under `out`: nothing of the person's
    /// `~/.android` is read or written.
    pub fn start(out: &Path) -> Result<Self, String> {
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

    pub fn wait_for_boot(&self) -> Result<(), String> {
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

    pub fn adb_output(&self, args: &[&str]) -> Result<String, String> {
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

    /// [`locate`] on the screen as it is, waited for.
    pub fn find(&self, needle: &str, by_tag: bool) -> Result<(i32, i32), String> {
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
    /// granted beforehand, and granted again until they are seen to hold.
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
    /// open — until the tagged view is on screen. A tag, not a word: the
    /// list's title is the host's name, which a scenario does not
    /// know in advance.
    pub fn back_until(&self, tag: &str) -> Result<(), String> {
        for _ in 0..3 {
            self.key(4)?;
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if self.has_tag(tag)? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        Err(format!("{tag:?} did not come back on screen"))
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

    /// A finger held past the long-press timeout (400 ms by default).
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

    /// Whether the system shows its on-screen keyboard now.
    fn keyboard_shown(&self) -> Result<bool, String> {
        Ok(self.adb_output(&["shell", "dumpsys", "input_method"])?.contains("mInputShown=true"))
    }

    pub fn wait_for_keyboard(&self, shown: bool) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if self.keyboard_shown()? == shown {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(format!("the keyboard is not {}", if shown { "up" } else { "down" }))
    }

    /// The keyboard is up now and does not go down in the next second and a
    /// half, not even to come back.
    pub fn keyboard_stays(&self) -> Result<(), String> {
        let until = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < until {
            if !self.keyboard_shown()? {
                return Err("the keyboard went down".into());
            }
        }
        Ok(())
    }

    pub fn rotate(&self, landscape: bool) -> Result<(), String> {
        self.adb(&["shell", "settings", "put", "system", "accelerometer_rotation", "0"])?;
        self.adb(&["shell", "settings", "put", "system", "user_rotation", if landscape { "1" } else { "0" }])
    }

    /// The notifications posted, as `dumpsys` lists them.
    pub fn notifications(&self) -> Result<String, String> {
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

    /// Until the heads-up of the notification titled `title` has come and
    /// gone. It slides in over the top of the app a moment after it is
    /// posted, and a tap meant for the row beneath its edge lands on it
    /// instead — expanding it, opening nothing — as a session's first row
    /// in the list does. Not seen within a few seconds, it is taken as
    /// never shown.
    pub fn wait_out_heads_up(&self, title: &str) -> Result<(), String> {
        let node = format!("text=\"{title}\" resource-id=\"android:id/title\"");
        let showing = |dump: &str| {
            dump.split("<window ")
                .any(|window| window.contains("package=\"com.android.systemui\"") && window.contains(&node))
        };
        let start = Instant::now();
        let mut seen = false;
        while start.elapsed() < SCREEN_WAIT {
            if let Ok(dump) = self.ui_dump_windows() {
                match (seen, showing(&dump)) {
                    (false, true) => seen = true,
                    (true, false) => return Ok(()),
                    (false, false) if start.elapsed() > Duration::from_secs(5) => return Ok(()),
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Err(format!("the heads-up about {title:?} stayed"))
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

    /// The colour of one pixel of the screen: red, green, blue.
    pub fn pixel(&self, x: i32, y: i32) -> Result<(u8, u8, u8), String> {
        let output = Command::new("adb")
            .env("ANDROID_USER_HOME", &self.home)
            .args(["-s", &self.serial, "exec-out", "screencap", "-p"])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("adb: {e}"))?;
        let mut decoder = png::Decoder::new(std::io::Cursor::new(output.stdout));
        // Eight bits a channel, whatever the screen was saved as.
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(|e| format!("screencap: {e}"))?;
        let mut pixels = vec![0; reader.output_buffer_size().ok_or("screencap: a picture too large")?];
        let frame = reader.next_frame(&mut pixels).map_err(|e| format!("screencap: {e}"))?;
        let (width, height) = (frame.width as usize, frame.height as usize);
        if x < 0 || y < 0 || x as usize >= width || y as usize >= height {
            return Err(format!("{x},{y} is off a screen of {width}x{height}"));
        }
        let each = frame.line_size / width;
        if each < 3 {
            return Err("screencap: a screen without colours".into());
        }
        let at = y as usize * frame.line_size + x as usize * each;
        Ok((pixels[at], pixels[at + 1], pixels[at + 2]))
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

    pub fn stop(mut self) {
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
