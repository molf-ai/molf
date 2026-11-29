//! `cargo xtask mobile-live`: the phone's layer 3 (spec/mobile.md,
//! its checks). Builds the APK through Gradle — which builds the core with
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
mod emulator;
mod scenarios;

use std::{
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use self::emulator::Emulator;

pub fn run(args: &[String]) -> ExitCode {
    // Without `..`: the scenarios put directories under it on the shell's
    // `PATH`, and zsh leaves an entry with a `..` component out of its
    // command table (`zsh -f`, `$commands[claude]`): with zsh as the login
    // shell, `claude` typed into a session ran the person's real Claude Code,
    // further down the path, instead of the stand-in in `fake-bin`.
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let workspace = workspace.canonicalize().unwrap_or(workspace);
    let out = target_dir(&workspace).join("mobile-live");
    if let Err(error) = std::fs::create_dir_all(&out) {
        eprintln!("cargo xtask mobile-live: cannot create {}: {error}", out.display());
        return ExitCode::FAILURE;
    }
    let scenarios: Vec<&str> = if args.is_empty() {
        vec!["hosts", "sessions", "terminal", "manage", "background", "voice"]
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
                "hosts" => scenarios::hosts(&emulator, &out)?,
                "sessions" => scenarios::sessions(&emulator, &out, &workspace)?,
                "terminal" => scenarios::terminal(&emulator, &out, &workspace)?,
                "manage" => scenarios::manage(&emulator, &out, &workspace)?,
                "background" => scenarios::background(&emulator, &out, &workspace)?,
                "voice" => scenarios::voice(&emulator, &out, &workspace)?,
                "select" => scenarios::select(&emulator, &out, &workspace)?,
                "pictures" => scenarios::pictures(&emulator, &out, &workspace)?,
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

fn target_dir(workspace: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
        Some(dir) if dir.is_relative() => workspace.join(dir),
        Some(dir) => dir,
        None => workspace.join("target"),
    }
}
