//! `cargo xtask live [filter] [-- test args]`: build `molf`, `molf-server` and
//! `molf-hold`, then run the `live` tests against that build (TS5).
//! `cargo xtask mobile-live [scenario…]`: the phone's layer 3, in `mobile.rs`.
//! `cargo xtask windows-image`, `windows-live [filter]`, `windows-package`,
//! `windows <verb>`:
//! the Windows stand, in `windows.rs`.
//!
//! Only building and running. Each test starts its own display, buses and
//! application and removes them itself, so a failed or interrupted run leaves
//! nothing for this task to clean up, and `cargo test -p live` works the same
//! way without it: the fixture then builds the application itself. What this
//! task adds is a test process without the person's display and buses.

mod mobile;
mod windows;

use std::{
    path::PathBuf,
    process::{Command, ExitCode},
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((task, rest)) if task == "live" => live(rest),
        Some((task, rest)) if task == "mobile-live" => mobile::run(rest),
        Some((task, rest))
            if matches!(task.as_str(), "windows-image" | "windows-live" | "windows-package" | "windows") =>
        {
            windows::run(task, rest)
        }
        _ => {
            eprintln!(
                "usage: cargo xtask live [filter] [-- test args] | mobile-live [scenario…] \
                 | windows-image [--rebuild] | windows-live [filter] | windows-package | windows <verb>"
            );
            ExitCode::from(2)
        }
    }
}

fn live(passed_on: &[String]) -> ExitCode {
    // `cargo run` names the cargo it came from; a bare `cargo` could be
    // another toolchain than the one that built this task.
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");

    // `molf-server` and `molf-hold` too: the window starts the daemon from
    // beside itself, and the daemon its holders from beside its own.
    let built = Command::new(&cargo)
        .current_dir(&workspace)
        .args(["build", "-p", "molf", "-p", "molf-server", "-p", "molf-hold"])
        .status();
    if !built.is_ok_and(|status| status.success()) {
        eprintln!("cargo xtask live: the application did not build");
        return ExitCode::FAILURE;
    }

    let target = match std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
        Some(dir) if dir.is_relative() => workspace.join(dir),
        Some(dir) => dir,
        None => workspace.join("target"),
    };
    let tested = Command::new(&cargo)
        .current_dir(&workspace)
        .args(["test", "-p", "live", "--"])
        .args(passed_on.iter().filter(|arg| *arg != "--"))
        .env("MOLF_APP_BIN", target.join("debug").join("molf"))
        // The person's display and buses stay out of the test process: every
        // test hands its children an environment of its own, and nothing
        // that reads these by default — xa11y's scale probe among them — can
        // reach the real desktop.
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("AT_SPI_BUS_ADDRESS")
        .status();
    match tested {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        _ => {
            eprintln!("cargo xtask live: failed; the evidence is in {}", target.join("live-out").display());
            ExitCode::FAILURE
        }
    }
}
