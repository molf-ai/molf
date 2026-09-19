//! Where the repository, the build and the fixtures are.

use std::path::PathBuf;

/// The repository root. Known at compile time: an xtask only ever runs out of
/// the checkout it was built from.
pub fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("the workspace root exists")
}

pub fn target_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
        // Cargo reads a relative one against the directory it was started in,
        // and so does this: the alias runs us from the same place.
        Some(dir) if dir.is_relative() => std::env::current_dir().unwrap_or_default().join(dir),
        Some(dir) => dir,
        None => workspace().join("target"),
    }
}

/// The debug build: what `cargo build -p molf` has just produced, and the one
/// whose panics carry line numbers.
pub fn app_binary() -> PathBuf {
    target_dir().join("debug").join("molf")
}

/// Stand-ins for the agent CLIs, for scenarios only (TS8, `agent`).
#[expect(dead_code, reason = "the `agent` scenario is planned, not written")]
pub fn fake_bin() -> PathBuf {
    workspace().join("crates/xtask/fixtures/fake-bin")
}
