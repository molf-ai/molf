//! A file of the daemon's machine read for a window (D449): the Markdown
//! file a terminal names, which the window shows in a panel. The path is
//! what the terminal shows, so it is read against the session's folder.
//!
//! The daemon runs as the person, and a terminal of theirs could `cat` the
//! same file: what they may read is the system's to say, and its refusal
//! is passed on. What is checked here is what would hurt the daemon or the
//! connection — a pipe or a device that never ends a read, a file of
//! gigabytes — and that the answer is text a panel can show.

use std::{
    io::Read as _,
    path::{Path, PathBuf},
};

use molf_proto::{FileFailure, FileText, READ_FILE_MAX, WirePath};

/// Where `path`, as a terminal shows it, is: `~/…` in `home`, an absolute
/// path where it says, anything else in the session's folder `cwd`.
pub fn resolve(path: &str, cwd: &Path, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix('~'), home) {
        (Some(""), Some(home)) => return home.to_path_buf(),
        (Some(rest), Some(home)) if rest.starts_with('/') => return home.join(rest.trim_start_matches('/')),
        _ => {}
    }
    let path = Path::new(path);
    if path.is_absolute() { path.to_path_buf() } else { cwd.join(path) }
}

/// The text of the file `path` names, read in the session's folder `cwd`.
pub fn read(path: &str, cwd: &Path, home: Option<&Path>) -> Result<FileText, FileFailure> {
    read_at(resolve(path, cwd, home), READ_FILE_MAX)
}

fn read_at(path: PathBuf, max: u64) -> Result<FileText, FileFailure> {
    let wire = || WirePath::new(path.clone());
    let unreadable = |error: std::io::Error| FileFailure::Unreadable { path: wire(), said: error.to_string() };
    // What is there, before it is opened: opening a pipe waits for a
    // writer, and a read from a device need never end.
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
            return Err(FileFailure::NotFound { path: wire() });
        }
        Err(error) => return Err(unreadable(error)),
    };
    if !meta.is_file() {
        return Err(FileFailure::NotAFile { path: wire() });
    }
    if meta.len() > max {
        return Err(FileFailure::TooLarge { path: wire(), size: meta.len() });
    }
    let file = std::fs::File::open(&path).map_err(unreadable)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    // A file that grew since it was looked at is read no further than the
    // limit and a byte, which says it is past it.
    file.take(max + 1).read_to_end(&mut bytes).map_err(unreadable)?;
    if bytes.len() as u64 > max {
        let size = std::fs::metadata(&path).map_or(bytes.len() as u64, |meta| meta.len());
        return Err(FileFailure::TooLarge { path: wire(), size });
    }
    let Ok(text) = String::from_utf8(bytes) else { return Err(FileFailure::NotText { path: wire() }) };
    // Where it really is: a link in it is read against its own folder.
    let found = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    tracing::debug!(path = %found.display(), bytes = text.len(), "file read for a window");
    Ok(FileText { path: WirePath::new(found), text })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_read_where_the_terminal_shows_it() {
        let (cwd, home) = (Path::new("/srv/app"), Some(Path::new("/home/u")));
        assert_eq!(resolve("docs/readme.md", cwd, home), Path::new("/srv/app/docs/readme.md"));
        assert_eq!(resolve("./a.md", cwd, home), Path::new("/srv/app/./a.md"));
        assert_eq!(resolve("/etc/motd", cwd, home), Path::new("/etc/motd"));
        assert_eq!(resolve("~/notes.md", cwd, home), Path::new("/home/u/notes.md"));
        assert_eq!(resolve("~", cwd, home), Path::new("/home/u"));
        assert_eq!(resolve("~bob/x.md", cwd, home), Path::new("/srv/app/~bob/x.md"), "only the daemon's own home");
        assert_eq!(resolve("~/notes.md", cwd, None), Path::new("/srv/app/~/notes.md"));
    }

    #[test]
    fn a_markdown_file_comes_back_with_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("docs/readme.md"), "# Read me\n\nSee [the rest](rest.md).\n").unwrap();
        let read = read("docs/../docs/readme.md", dir.path(), None).unwrap();
        assert_eq!(read.text, "# Read me\n\nSee [the rest](rest.md).\n");
        let real = std::fs::canonicalize(dir.path().join("docs/readme.md")).unwrap();
        assert_eq!(read.path.as_path(), real, "absolute, `..` resolved");
    }

    #[test]
    fn what_is_not_there_is_said_so() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plain"), "x").unwrap();
        for missing in ["nope.md", "plain/inside.md"] {
            let failure = read(missing, dir.path(), None).unwrap_err();
            assert_eq!(failure, FileFailure::NotFound { path: WirePath::new(dir.path().join(missing)) }, "{missing}");
        }
    }

    /// Only a regular file is opened: a folder has no text, and a pipe or a
    /// device would hold the read — and the daemon's thread — forever.
    #[test]
    fn only_a_regular_file_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let folder = read(".", dir.path(), None).unwrap_err();
        assert!(matches!(folder, FileFailure::NotAFile { .. }), "{folder:?}");
        #[cfg(unix)]
        {
            let device = read("/dev/zero", dir.path(), None).unwrap_err();
            assert!(matches!(device, FileFailure::NotAFile { .. }), "{device:?}");
            let socket = dir.path().join("socket.md");
            let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let socket = read("socket.md", dir.path(), None).unwrap_err();
            assert!(matches!(socket, FileFailure::NotAFile { .. }), "{socket:?}");
            let fifo = dir.path().join("fifo.md");
            let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: a NUL-terminated path that lives through the call.
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            let fifo = read("fifo.md", dir.path(), None).unwrap_err();
            assert!(matches!(fifo, FileFailure::NotAFile { .. }), "a pipe with no writer is never opened: {fifo:?}");
        }
    }

    #[test]
    fn a_file_past_the_limit_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.md");
        std::fs::write(&path, vec![b'a'; 11]).unwrap();
        assert!(read_at(path.clone(), 11).is_ok(), "the limit itself is let through");
        let failure = read_at(path.clone(), 10).unwrap_err();
        assert_eq!(failure, FileFailure::TooLarge { path: WirePath::new(path), size: 11 });
        let huge = dir.path().join("huge.md");
        std::fs::File::create(&huge).unwrap().set_len(READ_FILE_MAX + 1).unwrap();
        let failure = read("huge.md", dir.path(), None).unwrap_err();
        assert!(matches!(failure, FileFailure::TooLarge { size, .. } if size == READ_FILE_MAX + 1), "{failure:?}");
    }

    #[test]
    fn bytes_that_are_not_text_are_not_sent() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("logo.md"), [0x89, b'P', b'N', b'G', 0xff, 0xfe]).unwrap();
        let failure = read("logo.md", dir.path(), None).unwrap_err();
        assert!(matches!(failure, FileFailure::NotText { .. }), "{failure:?}");
    }

    #[cfg(unix)]
    #[test]
    fn what_the_system_refuses_is_passed_on_in_its_words() {
        use std::os::unix::fs::PermissionsExt as _;
        // Root reads anything: nothing to refuse.
        // SAFETY: no arguments, no state.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.md");
        std::fs::write(&path, "# no").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let failure = read("secret.md", dir.path(), None).unwrap_err();
        assert!(matches!(&failure, FileFailure::Unreadable { said, .. } if said.contains("ermission")), "{failure:?}");
    }
}
