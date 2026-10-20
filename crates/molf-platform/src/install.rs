//! Writing files that something may be running or reading at this moment —
//! the shell integration, which molf writes before every shell — so that a
//! second install is a no-op.
//!
//! A shell may be reading a script at the very moment the daemon writes it
//! again: a shell reads a script as it goes, so a file rewritten in place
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
/// in that window fails with `ETXTBSY`. The window is milliseconds; a caller
/// that execs what it just wrote retries on exactly that error.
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
    // The mode given to `open` is filtered through the umask, and the mode
    // asked for is the one meant.
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    drop(file);
    fs::rename(&temp, path)
}

/// `temp` in the place of `path`. Windows refuses to replace a file that is
/// in use, but will usually rename one: the busy file is moved aside under a
/// name of its own and swept up by a later install, once nothing holds it.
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

/// Deletes what earlier installs set aside for `path`; a file still in use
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

fn sibling(path: &Path) -> std::path::PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    path.with_file_name(name)
}
