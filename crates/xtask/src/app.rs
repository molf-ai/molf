use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

use crate::mobile::target_dir;

const INSTALLED: &str = "/Applications/molf.app";
const LSREGISTER: &str =
    "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

struct Options {
    debug: bool,
    install: bool,
}

pub fn run(args: &[String]) -> ExitCode {
    let mut options = Options { debug: false, install: false };
    for arg in args {
        match arg.as_str() {
            "--debug" => options.debug = true,
            "--install" => options.install = true,
            _ => {
                eprintln!("usage: cargo xtask app [--debug] [--install]");
                return ExitCode::from(2);
            }
        }
    }
    match assemble(&options) {
        Ok(bundle) => {
            eprintln!("==> {}", bundle.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("cargo xtask app: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The Mac window is the SwiftUI app of `apple/` (D174); its build puts the
/// daemon and the hook beside it and signs all three (`apple/daemon.sh`).
fn assemble(options: &Options) -> Result<PathBuf, String> {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let apple = workspace.join("apple");
    let configuration = if options.debug { "Debug" } else { "Release" };
    let derived = apple.join("build/app");
    run_tool(Command::new("xcodegen").current_dir(&apple).args(["--quiet", "-s", "project.yml"]))?;
    run_tool(
        Command::new("xcodebuild")
            .current_dir(&workspace)
            .args(["-project", "apple/molf.xcodeproj", "-scheme", "molf-mac", "-configuration", configuration])
            .arg("-derivedDataPath")
            .arg(&derived)
            .args(["-allowProvisioningUpdates", "-quiet", "build"]),
    )?;
    let built = derived.join(format!("Build/Products/{configuration}/molf.app"));
    let staged = target_dir(&workspace).join("molf.app.new");
    remove_dir(&staged)?;
    run_tool(Command::new("ditto").arg(&built).arg(&staged))?;
    run_tool(Command::new("codesign").args(["--verify", "--strict", "--deep"]).arg(&staged))?;
    let place = if options.install { PathBuf::from(INSTALLED) } else { target_dir(&workspace).join("molf.app") };
    replace(&staged, &place)?;
    if options.install {
        run_tool(Command::new(LSREGISTER).arg("-f").arg(&place))?;
    }
    Ok(place.canonicalize().unwrap_or(place))
}

/// The new bundle takes the old one's place by renames: a running molf keeps
/// its open executable, and nothing is ever half copied.
fn replace(staged: &Path, place: &Path) -> Result<(), String> {
    let incoming = place.with_extension("app.new");
    let aside = place.with_extension("app.old");
    remove_dir(&aside)?;
    if incoming != staged {
        remove_dir(&incoming)?;
        run_tool(Command::new("ditto").arg(staged).arg(&incoming))?;
        remove_dir(staged)?;
    }
    if place.exists() {
        fs::rename(place, &aside).map_err(|error| format!("cannot move the old bundle aside: {error}"))?;
    }
    fs::rename(&incoming, place).map_err(|error| format!("cannot put the new bundle in place: {error}"))?;
    remove_dir(&aside)
}

fn run_tool(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    match command.stdout(Stdio::inherit()).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{program} failed: {status}")),
        Err(error) => Err(format!("cannot run {program}: {error}")),
    }
}

fn remove_dir(dir: &Path) -> Result<(), String> {
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("cannot remove {}: {error}", dir.display()))
        }
        _ => Ok(()),
    }
}
