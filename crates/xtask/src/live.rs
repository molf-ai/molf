//! `cargo xtask live` (TS3): build the application, put a private display and
//! a private accessibility session around it, run the `live` crate inside,
//! and leave nothing behind — also after a failure or Ctrl-C.
//!
//! Written in Rust rather than shell for the teardown and for the platforms:
//! the difference between Linux and the rest is a `cfg`, not a second script.

use anyhow::Result;

use crate::exit;

/// On macOS the accessibility tree is reached through AXUIElement and needs
/// its own harness (permissions, no bus to start); that harness does not
/// exist yet. Saying so with a status of its own is the whole job here: a
/// green run that checked nothing is worse than no run (TS acceptance 4).
#[cfg(not(target_os = "linux"))]
pub fn run(_args: &[String]) -> Result<u8> {
    eprintln!(
        "cargo xtask live: unsupported on this platform ({}). The live layer runs on Linux only (TS3); \
         nothing was checked.",
        std::env::consts::OS
    );
    Ok(exit::UNSUPPORTED)
}

#[cfg(target_os = "linux")]
pub fn run(args: &[String]) -> Result<u8> {
    use std::{path::PathBuf, process::Command};

    use anyhow::{anyhow, bail};

    use crate::{
        environment::{Audience, Environment},
        paths,
        procs::{self, Group, Root},
    };

    let (mut build, mut binary, mut passed_on) = (true, None, Vec::new());
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--no-build" => build = false,
            "--bin" => binary = Some(PathBuf::from(rest.next().ok_or_else(|| anyhow!("--bin needs a path"))?)),
            // A bare `--` may arrive from the shell as well as from the alias;
            // libtest would take it for a filter.
            "--" => {}
            _ => passed_on.push(arg),
        }
    }
    let binary = binary.unwrap_or_else(paths::app_binary);

    for tool in ["Xvfb", "dbus-daemon"] {
        if procs::on_path(tool).is_none() {
            bail!("{tool} is not on PATH — run inside `nix develop` (A14)");
        }
    }

    if build {
        // `molf-hook` too: the daemon looks for it next to its own executable.
        let status = Group::spawn("cargo build", Command::new("cargo").args(["build", "-p", "molf", "-p", "molf-hook"]))?
            .wait()?;
        if !status.success() {
            eprintln!("cargo xtask live: the application did not build");
            return Ok(exit::ENVIRONMENT);
        }
    }

    let environment = Environment::start(1600, 1000, Audience::ScreenReader)?;
    // Every test keeps its directories under this root, so that a daemon a
    // killed test could not stop is still found and swept.
    let root = Root::create("molf-l", false)?;
    let artifacts = paths::workspace().join("out/live");
    std::fs::create_dir_all(&artifacts)?;

    let mut tests = Command::new("cargo");
    tests
        .args(["test", "-p", "live", "--", "--test-threads=1"])
        .args(passed_on)
        .env("MOLF_A11Y_READY", "1")
        .env("MOLF_APP_BIN", &binary)
        .env("MOLF_LIVE_ROOT", root.path())
        .env("MOLF_LIVE_OUT", &artifacts);
    environment.apply(&mut tests);
    let status = Group::spawn("cargo test", &mut tests)?.wait()?;

    if status.success() {
        Ok(exit::OK)
    } else {
        eprintln!("cargo xtask live: tests failed; tree dumps and screenshots are in {}", artifacts.display());
        Ok(exit::FAILED)
    }
}
