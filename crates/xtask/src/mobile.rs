//! `cargo xtask mobile-live`: the phone's layer 3 (plan/mobile.md,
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
    let scenarios: Vec<&str> =
        if args.is_empty() { vec!["hosts", "sessions"] } else { args.iter().map(String::as_str).collect() };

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
        for scenario in &scenarios {
            eprintln!("==> scenario {scenario}");
            match *scenario {
                "hosts" => hosts(&emulator, &out)?,
                "sessions" => sessions(&emulator, &out, &workspace)?,
                other => return Err(format!("unknown scenario {other}")),
            }
        }
        Ok(())
    })();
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

/// The app opens on the Computers screen with nothing paired yet.
fn hosts(emulator: &Emulator, out: &Path) -> Result<(), String> {
    emulator.adb(&["shell", "pm", "clear", "molf.app"])?;
    emulator.adb(&["shell", "am", "start", "-W", "-n", "molf.app/.MainActivity"])?;
    emulator.wait_for_text("No computers yet")?;
    emulator.screenshot(&out.join("hosts.png"))?;
    Ok(())
}

/// MB-2: a real daemon, pairing by the link (the QR's contents by `adb`),
/// the list as the window sees it, a second link of the same daemon, a
/// `cd` that renames a row, and a daemon restarted under the phone.
fn sessions(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let daemon = Daemon::start(workspace, out)?;
    let desk = daemon.connect()?;
    desk.subscribe()?;

    // Pairing: the link, with the daemon's loopback seen from the emulator.
    let link = desk.open_pairing()?;
    let link = link.replace("127.0.0.1", "10.0.2.2");
    eprintln!("==> deep link {link}");
    emulator.adb(&["shell", "pm", "clear", "molf.app"])?;
    emulator.open_link(&link)?;
    desk.wait_for_pairing(PairingClosedReason::Paired)?;
    emulator.wait_for_text("Sessions")?;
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

    // The daemon restarted: the list is back on its own.
    daemon.stop()?;
    let daemon = Daemon::start_again(daemon)?;
    let desk = daemon.connect()?;
    desk.subscribe()?;
    emulator.wait_for_text("alpha")?;
    emulator.wait_for_text("beta")?;
    emulator.screenshot(&out.join("sessions-restored.png"))?;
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

pub struct Emulator {
    process: Child,
    serial: String,
    home: PathBuf,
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
        Ok(Self { process, serial: format!("emulator-{PORT}"), home })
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

    pub fn wait_for_text(&self, needle: &str) -> Result<(), String> {
        let deadline = Instant::now() + SCREEN_WAIT;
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
