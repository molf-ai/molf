//! Project tasks that are too involved for a command line.
//!
//!   cargo xtask live [--no-build] [--bin PATH] [-- <libtest arguments>]
//!       the live layer (TS2–TS3): a private display and accessibility
//!       session, then `cargo test -p live -- --test-threads=1` inside it
//!   cargo xtask scenario <name> [--out DIR] [--keep] [--no-build] [--bin PATH]
//!       one acceptance scenario of TS8 on a private display; screenshots and
//!       a journal land in DIR (default `out/<name>/`)
//!   cargo xtask scenario --list
//!
//! CI (TS9). `live` is outside `default-members`, but `--workspace` takes
//! every member regardless, hence the explicit `--exclude`:
//!
//!   Linux:  cargo test --workspace --exclude live && cargo xtask live
//!           (then the written scenarios: cargo xtask scenario smoke, … window)
//!   macOS:  cargo build --workspace --exclude live
//!           cargo test --workspace --exclude live
//!
//! Exit status: 0 passed · 1 a step or a test failed · 2 the environment or
//! the command line is wrong · 3 the scenario is planned, not written ·
//! 4 unsupported on this platform. Never 0 for something that did not run.
//!
//! Rust rather than shell for three reasons (TS8): two platforms differ by a
//! `cfg` and not by a second script, output of the processes is read and
//! judged, and teardown is guaranteed — see `procs`.

// Off Linux both tasks refuse before they start anything, so everything
// behind them is unused there — by design, not by neglect.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

#[cfg(target_os = "linux")]
mod a11y;
mod bus;
mod display;
mod environment;
mod live;
mod paths;
mod procs;
mod scenario;
mod scenarios;

use std::{path::PathBuf, process::ExitCode};

use anyhow::{Result, bail};

pub mod exit {
    pub const OK: u8 = 0;
    pub const FAILED: u8 = 1;
    pub const ENVIRONMENT: u8 = 2;
    pub const PLANNED: u8 = 3;
    pub const UNSUPPORTED: u8 = 4;
}

const USAGE: &str = "usage: cargo xtask live [--no-build] [--bin PATH] [-- <libtest arguments>]\n       \
                     cargo xtask scenario <name> [--out DIR] [--keep] [--no-build] [--bin PATH]\n       \
                     cargo xtask scenario --list";

fn main() -> ExitCode {
    procs::watch_signals();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match args.first().map(String::as_str) {
        Some("live") => live::run(&args[1..]),
        Some("scenario") => scenario_task(&args[1..]),
        Some(other) => Err(anyhow::anyhow!("unknown task {other:?}\n{USAGE}")),
        None => Err(anyhow::anyhow!("{USAGE}")),
    };
    match outcome {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("xtask: {error:#}");
            ExitCode::from(exit::ENVIRONMENT)
        }
    }
}

fn list_scenarios() {
    for scenario in scenarios::ALL {
        let state = if scenario.run.is_some() { "written" } else { "planned" };
        println!("{:<9} {state:<8} {}", scenario.name, scenario.checks);
        println!("{:<9} {:<8} from: {} · answers to: {}", "", "", scenario.source, scenario.spec);
    }
}

fn scenario_task(args: &[String]) -> Result<u8> {
    let mut name = None;
    let mut out = None;
    let mut binary = None;
    let (mut keep, mut build) = (false, true);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--list" => {
                list_scenarios();
                return Ok(exit::OK);
            }
            "--keep" => keep = true,
            "--no-build" => build = false,
            "--out" => out = Some(PathBuf::from(rest.next().ok_or_else(|| anyhow::anyhow!("--out needs a directory"))?)),
            "--bin" => binary = Some(PathBuf::from(rest.next().ok_or_else(|| anyhow::anyhow!("--bin needs a path"))?)),
            flag if flag.starts_with('-') => bail!("unknown flag {flag}\n{USAGE}"),
            word if name.is_none() => name = Some(word.to_string()),
            word => bail!("one scenario at a time; {word:?} is one too many"),
        }
    }
    let Some(name) = name else { bail!("which scenario?\n{USAGE}") };
    let Some(scenario) = scenarios::find(&name) else {
        let known: Vec<&str> = scenarios::ALL.iter().map(|scenario| scenario.name).collect();
        bail!("no scenario {name:?}; known: {}", known.join(", "));
    };

    let Some(run) = scenario.run else {
        println!("scenario {name} — {}", scenario.checks);
        println!("from: {} · answers to: {}", scenario.source, scenario.spec);
        println!("planned steps:");
        for (index, step) in scenario.plan.iter().enumerate() {
            println!("{:>3}. {step}", index + 1);
        }
        eprintln!("scenario {name}: not implemented yet — nothing was checked");
        return Ok(exit::PLANNED);
    };

    // X11 on a virtual display: there is nothing to port this to on macOS
    // (TS10), and a scenario that "passes" there would be a lie.
    if !cfg!(target_os = "linux") {
        eprintln!(
            "cargo xtask scenario: unsupported on this platform ({}); scenarios drive an X11 display. \
             Nothing was checked.",
            std::env::consts::OS
        );
        return Ok(exit::UNSUPPORTED);
    }

    let binary = binary.unwrap_or_else(paths::app_binary);
    if scenario.needs_app {
        // Built here rather than trusted: a binary left over from before the
        // change under test answers new input by ignoring it, and that looks
        // exactly like a broken feature.
        if build {
            let status = procs::Group::spawn(
                "cargo build",
                std::process::Command::new("cargo").args(["build", "-p", "molf", "-p", "molf-hook"]),
            )?
            .wait()?;
            if !status.success() {
                eprintln!("scenario {name}: the application did not build — nothing was checked");
                return Ok(exit::ENVIRONMENT);
            }
        }
        if !binary.is_file() {
            bail!("{} does not exist — drop --no-build, or point --bin at a build", binary.display());
        }
    }

    let options = scenario::Options { out, keep, binary };
    let mut stage = scenario::Stage::open(&name, &options)?;
    run(&mut stage);
    Ok(if stage.finish() == 0 { exit::OK } else { exit::FAILED })
}
