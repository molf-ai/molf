//! Replacing a file so that a reader sees the old text or the new one, never
//! half of either (ST6, D7): temporary file → fsync → rename → fsync of the
//! directory.
//!
//! The last step is the one usually skipped. `rename` is atomic for readers,
//! but the *directory entry* is data too, and until the directory is synced a
//! power cut can bring back the old name pointing at nothing.

#[cfg(unix)]
use std::fs::File;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// Distinguishes temporaries of concurrent writers inside one process; the pid
/// in the name does the same across processes.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// The kernel gives up on a chain of links at 40 (`ELOOP`); so do we.
const MAX_LINKS: usize = 40;

/// Write `bytes` to `path`, creating the directory if it is missing.
///
/// An error means the file on disk is what it was before the call. Nothing
/// here retries or swallows: "saved" is reported by the caller only after this
/// returns `Ok` (S10). The one writer for everything molf keeps on disk — the
/// settings a person edits and the state files alike — so a fix to the ritual
/// reaches all of them.
///
/// The one step whose failure is *not* an error is the fsync of the directory
/// after the rename: by then every reader sees the new content, and reporting
/// "not saved" for a file that did change would be the lie S10 forbids in the
/// other direction. What is lost is only the guarantee across a power cut,
/// and that is logged.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = link_target(path)?;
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
    let temporary =
        directory.join(format!(".{name}.tmp-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));

    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&temporary)?;
        // The temporary is born with the umask's mode, usually 0644; renamed
        // over a file somebody made 0600 it would quietly make it readable to
        // everyone. The existing file's permissions are what the person chose.
        match fs::metadata(&target) {
            Ok(existing) => file.set_permissions(existing.permissions())?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &target)
    })();

    if let Err(error) = result {
        // Best effort: the temporary may not exist, and the error worth
        // reporting is the one that stopped the write.
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }

    // Windows cannot open a directory as a file, and NTFS journals the
    // rename itself: the entry is as durable as the data once it returns.
    #[cfg(unix)]
    if let Err(error) = File::open(&directory).and_then(|directory| directory.sync_all()) {
        tracing::warn!("{} is written, but its directory could not be synced: {error}", target.display());
    }
    Ok(())
}

/// People keep dotfiles in a repository and link them into place. Renaming
/// over the link would replace it with a plain file and quietly detach the
/// config from the repository, so the write goes to where the link points.
///
/// Followed by hand rather than with `canonicalize`: a link whose target does
/// not exist yet — a fresh clone of the dotfiles without that file — is a
/// place to write to, and `canonicalize` fails on it.
///
/// A chain longer than the kernel follows is its error, `ELOOP`, as opening
/// the path would be: writing over the last link reached would replace a
/// link with a plain file, the very thing following them is for.
fn link_target(path: &Path) -> io::Result<PathBuf> {
    let target = link_chain(path).pop().unwrap_or_else(|| path.to_path_buf());
    if fs::read_link(&target).is_ok() {
        #[cfg(unix)]
        return Err(io::Error::from_raw_os_error(libc::ELOOP));
        #[cfg(windows)]
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "too many levels of symbolic links"));
    }
    Ok(target)
}

/// `path`, then every link it leads through, ending with the first path that
/// is not a link (which may not exist). Relative targets are taken against
/// the directory of the link, as the kernel takes them.
pub fn link_chain(path: &Path) -> Vec<PathBuf> {
    let mut chain = vec![path.to_path_buf()];
    while chain.len() <= MAX_LINKS {
        let current = &chain[chain.len() - 1];
        let Ok(target) = fs::read_link(current) else {
            break;
        };
        let next = match current.parent() {
            Some(parent) => parent.join(target),
            None => target,
        };
        chain.push(next);
    }
    chain
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_chain_of_links_too_long_to_follow_is_refused_and_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("link-0");
        for n in 0..=MAX_LINKS {
            symlink(format!("link-{}", n + 1), temp.path().join(format!("link-{n}"))).unwrap();
        }
        let error = write(&path, b"text").unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ELOOP));
        for n in 0..=MAX_LINKS {
            assert!(fs::symlink_metadata(temp.path().join(format!("link-{n}"))).unwrap().is_symlink());
        }
    }

    // The same chain cut to the kernel's limit is written through.
    #[cfg(unix)]
    #[test]
    fn a_chain_of_links_the_kernel_follows_is_written_through() {
        let temp = tempfile::tempdir().unwrap();
        for n in 0..MAX_LINKS {
            symlink(format!("link-{}", n + 1), temp.path().join(format!("link-{n}"))).unwrap();
        }
        write(&temp.path().join("link-0"), b"text").unwrap();
        assert_eq!(fs::read_to_string(temp.path().join(format!("link-{MAX_LINKS}"))).unwrap(), "text");
    }

    #[test]
    fn writes_and_leaves_no_temporary() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("nested").join("file.json");
        write(&path, b"one").unwrap();
        write(&path, b"two").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        let names: Vec<_> =
            fs::read_dir(path.parent().unwrap()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_stays_a_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("dotfiles").join("settings.json");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "old").unwrap();
        let link = temp.path().join("settings.json");
        symlink(&real, &link).unwrap();

        write(&link, b"new").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_relative_link_is_written_through() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config");
        fs::create_dir_all(&config).unwrap();
        let link = config.join("settings.json");
        // Relative to the link's directory, and pointing at nothing yet.
        symlink("../dotfiles/settings.json", &link).unwrap();

        write(&link, b"first").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(temp.path().join("dotfiles").join("settings.json")).unwrap(), "first");
    }

    #[cfg(unix)]
    #[test]
    fn the_permissions_of_the_file_survive_a_write() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("secret.json");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        write(&path, b"new").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
