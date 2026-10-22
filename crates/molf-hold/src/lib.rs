//! A session's holder and the daemon's end of talking to it
//! (docs/plan/holders.md). The holder keeps the program alive across the
//! daemon's restarts and crashes; the daemon keeps the screen.

#[cfg(unix)]
pub mod client;
#[cfg(unix)]
mod holder;
pub mod wire;

#[cfg(unix)]
pub use holder::run;

/// The protocol this build speaks.
pub const VERSION: u16 = 1;
/// The oldest holder this build's daemon still talks to. Holders outlive
/// daemons, so this is the one exception to "one build" (D209); not raised
/// before the release.
pub const VERSION_MIN: u16 = 1;

/// `runtime/h/<id>-<pid>.sock`: the pid, so that a holder that does not
/// answer can be ended without talking to it.
pub fn socket_path(dir: &std::path::Path, id: u64, pid: u32) -> std::path::PathBuf {
    dir.join(format!("{id}-{pid}.sock"))
}

/// The session id and the holder's pid a socket's name gives.
pub fn parse_socket_name(path: &std::path::Path) -> Option<(u64, u32)> {
    let name = path.file_name()?.to_str()?.strip_suffix(".sock")?;
    let (id, pid) = name.split_once('-')?;
    Some((id.parse().ok()?, pid.parse().ok()?))
}

/// `molf-hold` for a test of another package, which cargo does not build a
/// binary of this one for: built once per test binary, by name, as the live
/// layer builds the window. `MOLF_HOLD` names one instead.
#[doc(hidden)]
pub fn built_for_tests() -> std::path::PathBuf {
    use std::path::{Path, PathBuf};
    static BUILT: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();
    if let Some(named) = std::env::var_os("MOLF_HOLD") {
        return PathBuf::from(named);
    }
    BUILT
        .get_or_init(|| {
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let built = std::process::Command::new(cargo)
                .current_dir(&workspace)
                .args(["build", "-q", "-p", "molf-hold"])
                .status()
                .map_err(|error| format!("cargo did not run: {error}"))?;
            if !built.success() {
                return Err(format!("`cargo build -p molf-hold` failed: {built}"));
            }
            let target = match std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
                Some(dir) if dir.is_relative() => workspace.join(dir),
                Some(dir) => dir,
                None => workspace.join("target"),
            };
            Ok(target.join("debug").join("molf-hold"))
        })
        .clone()
        .unwrap_or_else(|error| panic!("no holder to test with: {error}"))
}
