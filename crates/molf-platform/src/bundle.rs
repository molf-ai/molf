//! Where the tray sits in the macOS package (D326): a bundle of its own,
//! `molf.app/Contents/Helpers/molf-tray.app`, holding a copy of `molf`.
//! The daemon starts it from there and the tray starts the window from the
//! app around it; the layout is written once here and once in
//! `nix/macos-app.nix`, which builds it.
//!
//! The functions only read paths, so they are the same on every system;
//! what is macOS-only is calling them.

use std::path::{Path, PathBuf};

/// The tray's executable, relative to `molf.app/Contents`.
const TRAY: &str = "Helpers/molf-tray.app/Contents/MacOS/molf";

/// The tray of the package `server` belongs to, if it has one. The path is
/// resolved first: `bin/molf-server` of the package is a link into the app.
pub fn tray_beside(server: &Path) -> Option<PathBuf> {
    let server = std::fs::canonicalize(server).ok()?;
    let tray = server.parent()?.parent()?.join(TRAY);
    tray.is_file().then_some(tray)
}

/// The app's own `molf` when `tray` is the copy in the tray's bundle.
pub fn window_of_tray(tray: &Path) -> Option<PathBuf> {
    let contents = tray.ancestors().nth(5)?;
    (contents.join(TRAY) == tray).then(|| contents.join("MacOS/molf")).filter(|window| window.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    #[test]
    fn the_tray_and_the_window_find_each_other_in_the_package() {
        let root = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(root.path()).unwrap();
        let contents = root.join("molf.app/Contents");
        let (server, window, tray) =
            (contents.join("MacOS/molf-server"), contents.join("MacOS/molf"), contents.join(TRAY));
        for file in [&server, &window, &tray] {
            touch(file);
        }

        assert_eq!(tray_beside(&server), Some(tray.clone()));
        assert_eq!(window_of_tray(&tray), Some(window.clone()));
        assert_eq!(window_of_tray(&window), None, "the window is no tray");
        #[cfg(unix)]
        {
            let bin = root.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::os::unix::fs::symlink(&server, bin.join("molf-server")).unwrap();
            assert_eq!(tray_beside(&bin.join("molf-server")), Some(tray.clone()), "through the package's link");
        }

        // A build without the bundle — cargo's — has neither.
        let loose = root.join("target/debug");
        touch(&loose.join("molf-server"));
        touch(&loose.join("molf"));
        assert_eq!(tray_beside(&loose.join("molf-server")), None);
        assert_eq!(window_of_tray(&loose.join("molf")), None);
    }
}
