//! Writing files that something may be running or reading at this moment —
//! the agents' shims and hooks, which molf installs at every start — so that
//! a second install is a no-op.
//!
//! A shim may be running at the very moment the daemon restarts and installs
//! again: `/bin/sh` reads a script as it goes, so a file rewritten in place
//! under it is a script that changes mid-sentence. Hence rename-into-place, and
//! not even that when the content is already right.

use std::{fs, io, path::Path};
#[cfg(unix)]
use std::{
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
};

/// `content` at `path`, unless it is there already. `mode` is the Unix
/// permission bits; Windows has none to give.
#[cfg(windows)]
pub fn write_if_changed(path: &Path, content: &[u8], _mode: u32) -> io::Result<()> {
    if fs::read(path).is_ok_and(|existing| existing == content) {
        return Ok(());
    }
    let temp = sibling(path);
    let _ = fs::remove_file(&temp);
    fs::write(&temp, content)?;
    replace(&temp, path)
}

/// On Unix one hazard stays, and it is the caller's to avoid: while the file
/// is open for writing, a `fork` on another thread copies that descriptor
/// into the child, where it lives until the child's `exec`. An `exec` of the new script
/// in that window fails with `ETXTBSY`. The window is milliseconds and a person
/// typing `claude` is not that fast, but a daemon should install before it
/// starts spawning, and the tests — which do launch a shim the instant it is
/// written, next to other tests that fork — retry on exactly that error.
#[cfg(unix)]
pub fn write_if_changed(path: &Path, content: &[u8], mode: u32) -> io::Result<()> {
    if fs::read(path).is_ok_and(|existing| existing == content) {
        let current = fs::metadata(path)?.permissions().mode() & 0o777;
        if current != mode {
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        }
        return Ok(());
    }
    let temp = sibling(path);
    let _ = fs::remove_file(&temp);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&temp)?;
    file.write_all(content)?;
    // The mode given to `open` is filtered through the umask; a shim that is
    // not executable is no shim.
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    drop(file);
    fs::rename(&temp, path)
}

/// A symlink at `path` pointing at `target`.
#[cfg(unix)]
pub fn link_if_changed(path: &Path, target: &Path) -> io::Result<()> {
    if fs::read_link(path).is_ok_and(|existing| existing == target) {
        return Ok(());
    }
    let temp = sibling(path);
    let _ = fs::remove_file(&temp);
    std::os::unix::fs::symlink(target, &temp)?;
    fs::rename(&temp, path)
}

/// On Windows `path` is a hard link to `target` — a symlink needs Developer
/// Mode — or a copy where the two lie on different volumes. A link shares
/// the size and the time of change with its target, which is how one that is
/// already right is told from one to make again.
#[cfg(windows)]
pub fn link_if_changed(path: &Path, target: &Path) -> io::Result<()> {
    if same_content(path, target) {
        return Ok(());
    }
    let temp = sibling(path);
    let _ = fs::remove_file(&temp);
    if fs::hard_link(target, &temp).is_err() {
        fs::copy(target, &temp)?;
    }
    replace(&temp, path)
}

/// A copy of the program `source` at `path`: the Windows shim under a CLI's
/// name (D270). Unchanged code is the same file from build to build, and
/// then nothing is written.
#[cfg(windows)]
pub fn copy_if_changed(path: &Path, source: &Path) -> io::Result<()> {
    if fs::read(path).ok() == Some(fs::read(source)?) {
        return Ok(());
    }
    let temp = sibling(path);
    let _ = fs::remove_file(&temp);
    fs::copy(source, &temp)?;
    replace(&temp, path)
}

#[cfg(windows)]
fn same_content(path: &Path, target: &Path) -> bool {
    match (fs::metadata(path), fs::metadata(target)) {
        (Ok(a), Ok(b)) => a.len() == b.len() && a.modified().ok() == b.modified().ok(),
        _ => false,
    }
}

/// `temp` in the place of `path`. Windows will not replace or delete a
/// program that is running — a shim an agent waits in, a hook that is
/// reporting — but it will rename one: the busy file is moved aside under a
/// name of its own and swept up by a later install, once nothing runs it.
#[cfg(windows)]
fn replace(temp: &Path, path: &Path) -> io::Result<()> {
    sweep(path);
    match fs::rename(temp, path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            set_aside(path)?;
            fs::rename(temp, path)
        }
        Err(error) => {
            let _ = fs::remove_file(temp);
            Err(error)
        }
    }
}

/// Moves a busy `path` out of the way, to `<name>.<pid>-<n>.old`.
#[cfg(windows)]
fn set_aside(path: &Path) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}-{}.old", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
    fs::rename(path, path.with_file_name(name))
}

/// Deletes what earlier installs set aside for `path`; a file still running
/// stays for the next time.
#[cfg(windows)]
fn sweep(path: &Path) {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return };
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let other = entry.file_name();
        let other = other.to_string_lossy();
        if other.starts_with(&format!("{name}.")) && other.ends_with(".old") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        #[cfg(windows)]
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => set_aside(path),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn sibling(path: &Path) -> std::path::PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    path.with_file_name(name)
}
