//! A session's holder and the daemon's end of talking to it
//! (docs/spec/daemon.md DM16–DM18). The holder keeps the program alive
//! across the daemon's restarts and crashes; the daemon keeps the screen.
//!
//! What a holder decides is `core.rs`, without I/O or a clock. On Linux and
//! macOS the shell around it owns a pty and listens on a unix socket
//! (`holder_unix.rs`); on Windows it owns a pseudoconsole and listens on a
//! named pipe (`holder_windows.rs`, `pipe.rs`). The frames between holder
//! and daemon are the same (`wire.rs`), and so is the daemon's end
//! (`client.rs`).

pub mod client;
// The Windows holder still keeps its own state; it moves onto the core
// with its new names (plan/holders.md, S3).
#[cfg_attr(windows, allow(dead_code))]
mod core;
#[cfg(unix)]
mod holder_unix;
#[cfg(windows)]
mod holder_windows;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
mod win;
pub mod wire;

#[cfg(unix)]
pub use holder_unix::run;
#[cfg(windows)]
pub use holder_windows::run;

/// The protocol this build speaks.
pub const VERSION: u16 = 1;
/// The oldest holder this build's daemon still talks to. Holders outlive
/// daemons, so this is the one exception to "one build" (D209); not raised
/// before the release.
pub const VERSION_MIN: u16 = 1;

/// `runtime/h/<id>-<pid>.sock`: the pid, so that a holder that does not
/// answer can be ended without talking to it.
///
/// On Windows the file is no socket but a note of one line, the name of the
/// holder's named pipe. Pipes live in one namespace for the whole machine,
/// and the file is what says which daemon's directory a holder belongs to:
/// two daemons on two directories — the tests' — never take each other's.
pub fn socket_path(dir: &std::path::Path, id: u64, pid: u32) -> std::path::PathBuf {
    dir.join(format!("{id}-{pid}.sock"))
}

/// The session id and the holder's pid a socket's name gives.
pub fn parse_socket_name(path: &std::path::Path) -> Option<(u64, u32)> {
    let name = path.file_name()?.to_str()?.strip_suffix(".sock")?;
    let (id, pid) = name.split_once('-')?;
    Some((id.parse().ok()?, pid.parse().ok()?))
}

/// `molf-hold` beside `program`: where every build puts it — cargo, the
/// package, the installer, the window's copy on another host (RM4). There
/// is no other place to look: a holder found anywhere else could be another
/// build's, and a session would then run under a protocol nobody chose.
pub fn beside(program: &std::path::Path) -> std::path::PathBuf {
    program.with_file_name(format!("molf-hold{}", std::env::consts::EXE_SUFFIX))
}

/// `molf-hold` for a test of another package, which cargo does not build a
/// binary of this one for: built once per test binary, by name, as the live
/// layer builds the window.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn built_for_tests() -> std::path::PathBuf {
    use std::path::{Path, PathBuf};
    static BUILT: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let target = match std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
                Some(dir) if dir.is_relative() => workspace.join(dir),
                Some(dir) => dir,
                None => workspace.join("target"),
            };
            let exe = target.join("debug").join(format!("molf-hold{}", std::env::consts::EXE_SUFFIX));
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let built = std::process::Command::new(cargo)
                .current_dir(&workspace)
                .args(["build", "-q", "-p", "molf-hold"])
                .status()
                .map_err(|error| format!("cargo did not run: {error}"))?;
            // Built alone, the holder's dependencies have other features
            // than in a build of the whole workspace, and cargo relinks the
            // binary — which Windows refuses while a holder of an earlier
            // test still runs from it (seen on the stand: «failed to remove
            // file molf-hold.exe»). The binary there is the same code; the
            // workspace's own build has compiled it.
            let usable = built.success() || (cfg!(windows) && exe.is_file());
            if !usable {
                return Err(format!("`cargo build -p molf-hold` failed: {built}"));
            }
            Ok(exe)
        })
        .clone()
        .unwrap_or_else(|error| panic!("no holder to test with: {error}"))
}
