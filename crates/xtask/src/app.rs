use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

use crate::mobile::target_dir;

const BINARIES: [&str; 2] = ["molf", "molf-hook"];
const ICON_SIZES: [u32; 5] = [16, 32, 128, 256, 512];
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

fn assemble(options: &Options) -> Result<PathBuf, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = target_dir(&workspace);
    let profile = if options.debug { "debug" } else { "release" };
    let mut build = Command::new(&cargo);
    build.current_dir(&workspace).arg("build").args(BINARIES.iter().flat_map(|name| ["-p", name]));
    if !options.debug {
        build.arg("--release");
    }
    run_tool(&mut build)?;

    let staged = target.join("molf.app.new");
    remove_dir(&staged)?;
    let contents = staged.join("Contents");
    let executables = contents.join("MacOS");
    let resources = contents.join("Resources");
    for dir in [&executables, &resources] {
        fs::create_dir_all(dir).map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    }
    for name in BINARIES {
        let built = target.join(profile).join(name);
        fs::copy(&built, executables.join(name))
            .map_err(|error| format!("cannot copy {}: {error}", built.display()))?;
    }
    let plist = workspace.join("assets/macos/Info.plist");
    let text = fs::read_to_string(&plist).map_err(|error| format!("cannot read {}: {error}", plist.display()))?;
    fs::write(contents.join("Info.plist"), text.replace("@VERSION@", env!("CARGO_PKG_VERSION")))
        .map_err(|error| format!("cannot write Info.plist: {error}"))?;
    icon(&workspace.join("assets/icon/molf.png"), &staged.join("molf.iconset"), &resources.join("molf.icns"))?;

    let identity = signing_identity();
    if identity == "-" {
        eprintln!("no signing identity: signed ad hoc, and macOS asks for the microphone again after every build");
    }
    let entitlements = workspace.join("assets/macos/molf.entitlements");
    let sign = |path: &Path| {
        run_tool(
            Command::new("codesign")
                .args(["--force", "--options", "runtime", "--timestamp=none", "--sign", &identity])
                .arg("--entitlements")
                .arg(&entitlements)
                .arg(path),
        )
    };
    sign(&executables.join("molf-hook"))?;
    sign(&staged)?;
    run_tool(Command::new("codesign").args(["--verify", "--strict"]).arg(&staged))?;

    let place = if options.install { PathBuf::from(INSTALLED) } else { target.join("molf.app") };
    replace(&staged, &place)?;
    if options.install {
        run_tool(Command::new(LSREGISTER).arg("-f").arg(&place))?;
    }
    Ok(place.canonicalize().unwrap_or(place))
}

/// `MOLF_SIGN_IDENTITY`, else the first development or Developer ID
/// certificate in the keychain, else ad hoc. A certificate keeps the code's
/// designated requirement across builds, so the microphone permission and
/// the notification settings survive an update.
fn signing_identity() -> String {
    if let Ok(identity) = std::env::var("MOLF_SIGN_IDENTITY") {
        return identity;
    }
    let listed = Command::new("security").args(["find-identity", "-v", "-p", "codesigning"]).output();
    let text = listed.map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default();
    ["Developer ID Application:", "Apple Development:"]
        .iter()
        .find_map(|kind| {
            text.lines()
                .find(|line| line.contains(kind))
                .and_then(|line| line.split_whitespace().nth(1))
                .map(str::to_string)
        })
        .unwrap_or_else(|| "-".to_string())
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

fn icon(png: &Path, iconset: &Path, icns: &Path) -> Result<(), String> {
    fs::create_dir_all(iconset).map_err(|error| format!("cannot create {}: {error}", iconset.display()))?;
    for size in ICON_SIZES {
        for (scale, suffix) in [(1, ""), (2, "@2x")] {
            let pixels = (size * scale).to_string();
            let out = iconset.join(format!("icon_{size}x{size}{suffix}.png"));
            run_tool(Command::new("sips").args(["-z", &pixels, &pixels]).arg(png).arg("--out").arg(out))?;
        }
    }
    run_tool(Command::new("iconutil").args(["-c", "icns"]).arg(iconset).arg("-o").arg(icns))?;
    remove_dir(iconset)
}

fn run_tool(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    match command.stdout(Stdio::null()).status() {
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
