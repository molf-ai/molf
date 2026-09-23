//! Folders as the window chooses and shows them.

use std::path::{Path, PathBuf};

use molf_platform::Dirs;

/// Where a terminal opens when nothing better is known. Without a home, the
/// root: a folder that surely exists, rather than the window process's own
/// working directory, which is whatever the launcher happened to use.
pub fn home_or_root(dirs: &Dirs) -> PathBuf {
    dirs.home.clone().unwrap_or_else(|| PathBuf::from("/"))
}

/// A folder as a person reads it: under the home folder, from `~`.
pub fn short_path(path: &Path, home: Option<&Path>) -> String {
    match home.map(|home| path.strip_prefix(home)) {
        Some(Ok(rest)) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(Ok(rest)) => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_under_home_is_shown_from_the_tilde() {
        let home = Some(Path::new("/home/ada"));
        assert_eq!(short_path(Path::new("/home/ada"), home), "~");
        assert_eq!(short_path(Path::new("/home/ada/src/molf"), home), "~/src/molf");
        // A prefix of the name is not a parent folder.
        assert_eq!(short_path(Path::new("/home/adam"), home), "/home/adam");
        assert_eq!(short_path(Path::new("/home/ada/x"), None), "/home/ada/x");
    }
}
