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
pub mod peer;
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
/// The oldest daemon protocol that understands what this build's holder
/// says (`Hello::min_daemon`). The protocol only grows, so it stays 1 until
/// a frame changes meaning — and a daemon older than that leaves the holder
/// alone rather than end it (D313).
pub const MIN_DAEMON: u16 = 1;

/// The name a holder listens under: random, drawn by the daemon that starts
/// it (D311). Neither the session's id nor a pid — a pid outlives nothing,
/// and a name that outlived its holder must never lead to another process.
/// 64 bits on Unix, where the private directory is what keeps it; 128 on
/// Windows, where the pipe's name is in a namespace the whole machine
/// shares.
///
/// From `RandomState`, whose keys the standard library takes from the
/// system's random source: the holder links libc or windows-sys alone, and
/// the name needs to be unlike any other, not secret — the directory is the
/// user's own and both ends check who is on the other (`peer.rs`).
pub fn new_name() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static DRAWN: AtomicU64 = AtomicU64::new(0);
    let word = || {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(DRAWN.fetch_add(1, Ordering::Relaxed));
        hasher.write_u32(std::process::id());
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        hasher.write_u128(now.as_nanos());
        hasher.finish()
    };
    if cfg!(windows) { format!("{:016x}{:016x}", word(), word()) } else { format!("{:016x}", word()) }
}

/// What follows a holder's name in `runtime/h`: its socket on Unix; on
/// Windows an empty marker, whose name gives the pipe's (`pipe::name`).
pub const SUFFIX: &str = if cfg!(windows) { "pipe" } else { "sock" };

/// Hex digits in a name.
const NAME_LEN: usize = if cfg!(windows) { 32 } else { 16 };

/// `runtime/h/<name>.sock` — `.pipe` on Windows.
pub fn holder_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    dir.join(format!("{name}.{SUFFIX}"))
}

/// Whether `name` is one [`new_name`] draws: what a holder takes for its
/// `--name`, so that nothing else ends up in the directory or a pipe's name.
pub fn is_name(name: &str) -> bool {
    name.len() == NAME_LEN && name.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `path` is a holder's in `runtime/h`. Says nothing of whether a
/// holder is still there: only connecting does.
pub fn is_holder_name(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|suffix| suffix == SUFFIX)
        && path.file_stem().and_then(|stem| stem.to_str()).is_some_and(is_name)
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// Names do not repeat, and only a drawn name is a holder's: no id, no
    /// pid, nothing that could lead out of the directory.
    #[test]
    fn a_name_is_drawn_fresh_and_only_a_drawn_name_is_a_holders() {
        let names: std::collections::HashSet<String> = (0..1000).map(|_| new_name()).collect();
        assert_eq!(names.len(), 1000);
        let name = names.iter().next().unwrap();
        assert!(is_name(name));
        assert!(is_holder_name(&holder_path(Path::new("/run/h"), name)));
        assert!(!is_holder_name(Path::new(&format!("/run/h/{name}.tmp"))));
        assert!(!is_holder_name(Path::new("/run/h/7-1234.sock")));
        assert!(!is_name("../etc"));
        assert!(!is_name(&name.to_uppercase()));
    }
}
