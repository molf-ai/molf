//! Writing the installed files so that a second `install` is a no-op.
//!
//! A shim may be running at the very moment the daemon restarts and installs
//! again: `/bin/sh` reads a script as it goes, so a file rewritten in place
//! under it is a script that changes mid-sentence. Hence rename-into-place, and
//! not even that when the content is already right.

use std::{
    fs,
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

/// Returns whether anything was written.
///
/// One hazard stays, and it is the caller's to avoid: while the file is open
/// for writing, a `fork` on another thread copies that descriptor into the
/// child, where it lives until the child's `exec`. An `exec` of the new script
/// in that window fails with `ETXTBSY`. The window is milliseconds and a person
/// typing `claude` is not that fast, but a daemon should install before it
/// starts spawning, and the tests — which do launch a shim the instant it is
/// written, next to other tests that fork — retry on exactly that error.
pub fn write_if_changed(path: &Path, content: &[u8], mode: u32) -> io::Result<bool> {
    if fs::read(path).is_ok_and(|existing| existing == content) {
        let current = fs::metadata(path)?.permissions().mode() & 0o777;
        if current != mode {
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
            return Ok(true);
        }
        return Ok(false);
    }
    let temp = sibling(path);
    let _ = fs::remove_file(&temp);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temp)?;
    file.write_all(content)?;
    // The mode given to `open` is filtered through the umask; a shim that is
    // not executable is no shim.
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    drop(file);
    fs::rename(&temp, path)?;
    Ok(true)
}

/// A symlink at `path` pointing at `target`. Returns whether it was changed.
pub fn link_if_changed(path: &Path, target: &Path) -> io::Result<bool> {
    if fs::read_link(path).is_ok_and(|existing| existing == target) {
        return Ok(false);
    }
    let temp = sibling(path);
    let _ = fs::remove_file(&temp);
    std::os::unix::fs::symlink(target, &temp)?;
    fs::rename(&temp, path)?;
    Ok(true)
}

pub fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn sibling(path: &Path) -> std::path::PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    path.with_file_name(name)
}
