use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

use crate::mobile::target_dir;

const BINARIES: [&str; 2] = ["molf", "molf-hook"];
const ICON_SIZES: [u32; 5] = [16, 32, 128, 256, 512];

pub fn run(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!("usage: cargo xtask app");
        return ExitCode::from(2);
    }
    match assemble() {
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

fn assemble() -> Result<PathBuf, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = target_dir(&workspace);
    let packages = BINARIES.iter().flat_map(|name| ["-p", name]);
    run_tool(Command::new(&cargo).current_dir(&workspace).arg("build").args(packages))?;

    let bundle = target.join("molf.app");
    let staged = target.join("molf.app.new");
    remove_dir(&staged)?;
    let contents = staged.join("Contents");
    let executables = contents.join("MacOS");
    let resources = contents.join("Resources");
    for dir in [&executables, &resources] {
        fs::create_dir_all(dir).map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    }
    for name in BINARIES {
        let built = target.join("debug").join(name);
        fs::copy(&built, executables.join(name))
            .map_err(|error| format!("cannot copy {}: {error}", built.display()))?;
    }
    let plist = workspace.join("assets/macos/Info.plist");
    let text = fs::read_to_string(&plist).map_err(|error| format!("cannot read {}: {error}", plist.display()))?;
    fs::write(contents.join("Info.plist"), text.replace("@VERSION@", env!("CARGO_PKG_VERSION")))
        .map_err(|error| format!("cannot write Info.plist: {error}"))?;
    icon(&workspace.join("assets/icon/molf.png"), &staged.join("molf.iconset"), &resources.join("molf.icns"))?;

    run_tool(Command::new("codesign").args(["--force", "--sign", "-"]).arg(executables.join("molf-hook")))?;
    run_tool(Command::new("codesign").args(["--force", "--sign", "-"]).arg(&staged))?;

    let replaced = target.join("molf.app.old");
    remove_dir(&replaced)?;
    if bundle.exists() {
        fs::rename(&bundle, &replaced).map_err(|error| format!("cannot move the old bundle aside: {error}"))?;
    }
    fs::rename(&staged, &bundle).map_err(|error| format!("cannot put the new bundle in place: {error}"))?;
    remove_dir(&replaced)?;
    Ok(bundle.canonicalize().unwrap_or(bundle))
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
