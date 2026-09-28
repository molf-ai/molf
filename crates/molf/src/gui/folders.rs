//! Folders as the window chooses them.

use std::path::PathBuf;

use molf_platform::Dirs;

/// Where a terminal opens when nothing better is known. Without a home, the
/// root: a folder that surely exists, rather than the window process's own
/// working directory, which is whatever the launcher happened to use.
pub fn home_or_root(dirs: &Dirs) -> PathBuf {
    dirs.home.clone().unwrap_or_else(|| PathBuf::from("/"))
}
