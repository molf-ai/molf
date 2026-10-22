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

/// `files` copied into `root/<hash of their contents>/`, unless they are
/// there already, and that folder. Windows will not replace a program file
/// a process runs, and a session's holder runs for weeks (spec/windows.md
/// WIN9a): run from a copy, it leaves the files of the installation free to
/// be replaced by an update. Every build's files get a folder of their own,
/// so a holder of an older build keeps its own.
///
/// The other folders under `root` are removed when nothing runs from them:
/// Windows refuses to delete a running program, and a folder whose program
/// cannot be deleted is one a holder still runs from — it stays for the
/// next time. On Unix nothing calls this.
pub fn pinned_copy(root: &Path, files: &[&Path]) -> io::Result<std::path::PathBuf> {
    let dir = root.join(content_hash(files)?);
    fs::create_dir_all(&dir)?;
    for file in files {
        let name = file.file_name().ok_or_else(|| io::Error::other(format!("no file name: {}", file.display())))?;
        let target = dir.join(name);
        if fs::metadata(&target).is_ok_and(|there| fs::metadata(file).is_ok_and(|here| here.len() == there.len())) {
            continue;
        }
        // Whole or not at all: a copy cut short by a crash is a temporary
        // file, never a program under the right name.
        let temp = sibling(&target);
        fs::copy(file, &temp)?;
        if let Err(error) = fs::rename(&temp, &target) {
            let _ = fs::remove_file(&temp);
            // Another daemon put the same bytes there a moment ago.
            if !target.is_file() {
                return Err(error);
            }
        }
    }
    sweep_copies(root, &dir, files);
    Ok(dir)
}

/// FNV-1a over each file's name and bytes: stable from build to build of
/// molf, which `DefaultHasher` does not promise. Not a defence — whoever can
/// write the folder is this user — only a name per content.
fn content_hash(files: &[&Path]) -> io::Result<String> {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for file in files {
        feed(file.file_name().unwrap_or_default().as_encoded_bytes());
        feed(&[0]);
        feed(&fs::read(file)?);
    }
    Ok(format!("{hash:016x}"))
}

/// Removes the folders beside `keep` that no process runs from. The programs
/// go first: one that is running cannot, and its folder is left whole.
fn sweep_copies(root: &Path, keep: &Path, files: &[&Path]) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep || !path.is_dir() {
            continue;
        }
        let programs = files.iter().filter_map(|file| file.file_name()).map(|name| path.join(name));
        let mut busy = false;
        for program in programs.filter(|program| program.extension().is_some_and(|ext| ext == "exe")) {
            if program.exists() && fs::remove_file(&program).is_err() {
                busy = true;
                break;
            }
        }
        if !busy {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

#[cfg(test)]
mod pinned_copy_tests {
    use super::*;

    /// The same bytes land in the same folder; other bytes in another, and
    /// the first folder, which nothing runs from, is gone.
    #[test]
    fn a_copy_per_content_and_the_unused_ones_swept() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir_all(&source).unwrap();
        let exe = source.join("molf-hold.exe");
        let dll = source.join("conpty.dll");
        fs::write(&exe, b"holder one").unwrap();
        fs::write(&dll, b"console").unwrap();
        let root = temp.path().join("hold");
        let first = pinned_copy(&root, &[&exe, &dll]).unwrap();
        assert_eq!(fs::read(first.join("molf-hold.exe")).unwrap(), b"holder one");
        assert_eq!(fs::read(first.join("conpty.dll")).unwrap(), b"console");
        assert_eq!(pinned_copy(&root, &[&exe, &dll]).unwrap(), first, "the same bytes, the same folder");

        fs::write(&exe, b"holder two").unwrap();
        let second = pinned_copy(&root, &[&exe, &dll]).unwrap();
        assert_ne!(second, first);
        assert_eq!(fs::read(second.join("molf-hold.exe")).unwrap(), b"holder two");
        assert!(!first.exists(), "a folder nothing runs from stays");
    }
}
