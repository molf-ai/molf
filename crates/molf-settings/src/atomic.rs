//! Replacing a file so that a reader sees the old text or the new one, never
//! half of either (ST6, D7): temporary file → fsync → rename → fsync of the
//! directory.
//!
//! The last step is the one usually skipped. `rename` is atomic for readers,
//! but the *directory entry* is data too, and until the directory is synced a
//! power cut can bring back the old name pointing at nothing.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// Distinguishes temporaries of concurrent writers inside one process; the pid
/// in the name does the same across processes.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write `bytes` to `path`, creating the directory if it is missing.
///
/// An error means the file on disk is what it was before the call. Nothing
/// here retries or swallows: "saved" is reported by the caller only after this
/// returns `Ok` (S10).
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = resolve_symlink(path)?;
    let directory = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&directory)?;

    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path has no file name"))?
        .to_string_lossy()
        .into_owned();
    let temporary = directory.join(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));

    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &target)?;
        File::open(&directory)?.sync_all()
    })();

    if result.is_err() {
        // Best effort: the temporary may not exist, and the error worth
        // reporting is the one that stopped the write.
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// People keep dotfiles in a repository and link them into place. Renaming
/// over the link would replace it with a plain file and quietly detach the
/// config from the repository, so the write goes to where the link points.
fn resolve_symlink(path: &Path) -> io::Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => fs::canonicalize(path),
        _ => Ok(path.to_path_buf()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_leaves_no_temporary() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("nested").join("file.json");
        write(&path, b"one").unwrap();
        write(&path, b"two").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
    }

    #[test]
    fn a_symlink_stays_a_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("dotfiles").join("settings.json");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "old").unwrap();
        let link = temp.path().join("settings.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        write(&link, b"new").unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
    }
}
