//! Files clients hand to sessions' programs (D364): where they lie on this
//! host, what they are called, and when they go.
//!
//! `<runtime>/uploads/<session>/<n>.<kind>`. The runtime directory because
//! it is this user's alone (0700) and lives no longer than the files need
//! to: a picture pasted into a message is read by the agent once, and the
//! conversation keeps its own copy. The name is the daemon's — a number and
//! the kind the bytes say they are — never the client's: the path is pasted
//! into a program that splits what it is given at a space before a slash
//! and takes a picture by its extension alone (Claude Code 2.1.302:
//! `.png .jpg .jpeg .gif .webp`).
//!
//! A session's files go with the session; a daemon that starts clears what
//! the one before it left, whose sessions are gone and whose numbers will be
//! given again. A file a connection began and did not finish goes with the
//! connection (`Partial`'s drop).

use std::{
    fs,
    io::{self, Seek as _, SeekFrom, Write as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use molf_proto::{CallError, ErrorCode, SessionId, UPLOAD_MAX, UPLOAD_PIECE_MAX};

pub struct Uploads {
    root: PathBuf,
    /// The next file's number, across sessions: two files never share a
    /// name, even in the moment a session's folder is being removed.
    next: AtomicU64,
}

impl Uploads {
    /// Uploads under `root`, cleared of a daemon before this one's.
    pub fn new(root: PathBuf) -> Self {
        remove(&root);
        Self { root, next: AtomicU64::new(1) }
    }

    #[cfg(test)]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A new file of `size` bytes for `session`, its kind told by its first
    /// piece and, failing that, by the `name` it had.
    pub fn begin(&self, session: SessionId, name: &str, size: u64, first: &[u8]) -> Result<Partial, CallError> {
        if size > UPLOAD_MAX || first.len() > UPLOAD_PIECE_MAX {
            return Err(CallError::new(ErrorCode::TooLarge));
        }
        if size == 0 {
            return Err(CallError::failed("an empty file"));
        }
        let dir = self.root.join(session.0.to_string());
        private_dir(&dir).map_err(|error| failed("upload folder", &dir, &error))?;
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{number}.{}", kind(first, name)));
        let file = private_file(&path).map_err(|error| failed("upload", &path, &error))?;
        Ok(Partial { session, path, file: Some(file), size, written: 0 })
    }

    /// The session is gone: so are its files.
    pub fn forget(&self, session: SessionId) {
        remove(&self.root.join(session.0.to_string()));
    }
}

/// A file being written, piece by piece. Dropped before its last piece, it
/// is removed: half a picture is no picture.
pub struct Partial {
    pub session: SessionId,
    path: PathBuf,
    /// `None` once the last piece is in.
    file: Option<fs::File>,
    pub size: u64,
    written: u64,
}

impl Partial {
    /// One piece at `offset`, which must be where the last one ended. The
    /// file's path once this was the last piece.
    pub fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<Option<PathBuf>, CallError> {
        let Some(file) = self.file.as_mut() else { return Err(CallError::new(ErrorCode::Stale)) };
        if offset != self.written {
            return Err(CallError::mismatch(ErrorCode::Stale, offset, self.written));
        }
        let end = self.written + bytes.len() as u64;
        if bytes.len() > UPLOAD_PIECE_MAX || end > self.size {
            return Err(CallError::new(ErrorCode::TooLarge));
        }
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(bytes))
            .map_err(|error| failed("upload", &self.path, &error))?;
        self.written = end;
        if end < self.size {
            return Ok(None);
        }
        let file = self.file.take().expect("checked above");
        // Written down before it is named to anyone: the agent reads it as
        // soon as the path is pasted.
        file.sync_data().map_err(|error| failed("upload", &self.path, &error))?;
        Ok(Some(self.path.clone()))
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// The extension a file is given: a picture's by what its bytes are, so
/// that a screenshot from a clipboard that called itself `image` is still a
/// `.png`; anything else by the extension it came with, if that is a plain
/// word.
fn kind(first: &[u8], name: &str) -> String {
    if let Some(picture) = picture(first) {
        return picture.to_string();
    }
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .filter(|extension| (1..=8).contains(&extension.len()) && extension.bytes().all(|b| b.is_ascii_alphanumeric()))
        .map_or_else(|| "bin".to_string(), str::to_ascii_lowercase)
}

/// The kinds of picture Claude Code takes from a pasted path, by their
/// first bytes.
fn picture(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

fn failed(what: &str, path: &Path, error: &io::Error) -> CallError {
    tracing::warn!(path = %path.display(), "{what} not written: {error}");
    CallError::failed(format!("{what} not written: {error}"))
}

fn remove(path: &Path) {
    match fs::remove_dir_all(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(path = %path.display(), "uploads not removed: {error}"),
    }
}

#[cfg(unix)]
fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

#[cfg(not(unix))]
fn private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn private_file(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

#[cfg(not(unix))]
fn private_file(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new().write(true).create_new(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    fn uploads() -> (tempfile::TempDir, Uploads) {
        let temp = tempfile::tempdir().unwrap();
        let uploads = Uploads::new(temp.path().join("uploads"));
        (temp, uploads)
    }

    #[test]
    fn a_file_is_written_piece_by_piece_and_named_by_its_kind() {
        let (_temp, uploads) = uploads();
        let mut partial = uploads.begin(SessionId(4), "clipboard", PNG.len() as u64, &PNG[..9]).unwrap();
        assert_eq!(partial.write(0, &PNG[..9]).unwrap(), None);
        let error = partial.write(10, &PNG[10..]).unwrap_err();
        assert_eq!(error.code, ErrorCode::Stale, "a gap");
        let path = partial.write(9, &PNG[9..]).unwrap().expect("the last piece");
        assert_eq!(path.extension().unwrap(), "png");
        assert!(path.starts_with(uploads.root().join("4")), "{}", path.display());
        assert_eq!(fs::read(&path).unwrap(), PNG);
        drop(partial);
        assert!(path.exists(), "a finished file stays");
        uploads.forget(SessionId(4));
        assert!(!path.exists(), "until its session goes");
    }

    #[test]
    fn half_a_file_is_no_file() {
        let (_temp, uploads) = uploads();
        let mut partial = uploads.begin(SessionId(1), "a.jpeg", 10, b"\xff\xd8\xff").unwrap();
        partial.write(0, b"\xff\xd8\xff").unwrap();
        let path = partial.path.clone();
        assert_eq!(path.extension().unwrap(), "jpg");
        drop(partial);
        assert!(!path.exists());
    }

    #[test]
    fn too_big_or_empty_is_refused_and_a_name_is_only_a_hint() {
        let (_temp, uploads) = uploads();
        let error = uploads.begin(SessionId(1), "huge.png", UPLOAD_MAX + 1, PNG).err().unwrap();
        assert_eq!(error.code, ErrorCode::TooLarge);
        assert!(uploads.begin(SessionId(1), "nothing", 0, b"").is_err());
        let mut partial = uploads.begin(SessionId(1), "notes.TXT", 5, b"hello").unwrap();
        assert_eq!(partial.write(0, b"hello and more").unwrap_err().code, ErrorCode::TooLarge, "past its size");
        assert_eq!(kind(b"hello", "notes.TXT"), "txt");
        assert_eq!(kind(b"hello", "a picture; rm -rf.p n g"), "bin", "an extension with a space is no word");
        assert_eq!(kind(b"RIFF\0\0\0\0WEBPVP8 ", "x"), "webp");
        assert_eq!(kind(b"GIF89a", "x.png"), "gif", "the bytes over the name");
    }

    #[test]
    fn a_new_daemon_clears_what_the_last_one_left() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("uploads");
        fs::create_dir_all(root.join("1")).unwrap();
        fs::write(root.join("1/1.png"), PNG).unwrap();
        let _uploads = Uploads::new(root.clone());
        assert!(!root.join("1").exists());
    }
}
