//! Reading a working file: regular files only, whole, with a content version.

use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    path::Path,
    time::{Duration, SystemTime},
};

use sha2::{Digest, Sha256};

/// Offsets on the wire are `u32` (`Highlight`, `DiffOp`), so text past this
/// size cannot be addressed. This is the one size limit here and it belongs to
/// the protocol, not to a budget (V9).
pub(crate) const MAX_TEXT_BYTES: u64 = u32::MAX as u64;
pub(crate) const LIMIT_NAME: &str = "wire_offset_u32";

/// How many times a read is repeated when the file changed underneath it.
/// Not a retry of failures: a writer that is still going produces a torn
/// read, and its next signal brings the document back here anyway.
const TORN_READ_ATTEMPTS: usize = 3;

/// Timestamps this close to the moment they were looked at are not trusted:
/// a second write inside the filesystem's timestamp granularity (up to 2 s on
/// FAT, 1 s on older ext) leaves size and mtime exactly as they were. Git's
/// "racy" rule, for the same reason.
const RACY_WINDOW: Duration = Duration::from_secs(2);

/// What `stat` says about a file, for deciding whether a scheduled check has
/// to read it again. Never the proof that content is unchanged after a
/// *signal* — those always re-read (V4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StatSig {
    dev: u64,
    ino: u64,
    mode: u32,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl StatSig {
    pub fn of(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            mode: meta.mode(),
            size: meta.size(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        }
    }

    /// Without following a link: the link itself is one of the things that
    /// can change.
    pub fn of_path(path: &Path) -> Option<Self> {
        fs::symlink_metadata(path).ok().as_ref().map(Self::of)
    }

    fn modified(&self) -> SystemTime {
        let newest = self.mtime.max(self.ctime);
        let nanos = Duration::new(newest.0.unsigned_abs(), newest.1.clamp(0, 999_999_999) as u32);
        if newest.0 >= 0 { SystemTime::UNIX_EPOCH + nanos } else { SystemTime::UNIX_EPOCH - nanos }
    }
}

/// Everything a document depends on, as `stat` sees it, and when it was seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheapSig {
    pub files: Vec<Option<StatSig>>,
    pub taken: SystemTime,
}

impl CheapSig {
    pub fn take(paths: &[&Path]) -> Self {
        // The clock is read first: a write landing between the two is then
        // inside the racy window rather than invisibly before it.
        let taken = SystemTime::now();
        Self { files: paths.iter().map(|path| StatSig::of_path(path)).collect(), taken }
    }

    /// True when a scheduled check may skip reading: nothing `stat` can see
    /// moved since `earlier`, and none of it was fresh enough to hide a write.
    pub fn proves_unchanged_since(&self, earlier: &CheapSig) -> bool {
        self.files == earlier.files
            && earlier.files.iter().flatten().all(|sig| match earlier.taken.duration_since(sig.modified()) {
                Ok(age) => age > RACY_WINDOW,
                // Modified "after" it was looked at: a clock that jumped.
                Err(_) => false,
            })
    }
}

#[derive(Debug)]
pub(crate) enum FileRead {
    Bytes(Vec<u8>),
    Missing,
    Directory,
    /// A device, socket or FIFO. Never opened: opening a FIFO waits for a
    /// writer, and opening a device can do things (V12).
    Special,
    TooLarge(u64),
    Failed(io::Error),
}

pub(crate) fn read_regular(path: &Path) -> FileRead {
    let mut last = None;
    for _ in 0..TORN_READ_ATTEMPTS {
        match read_once(path) {
            Ok((bytes, true)) => return FileRead::Bytes(bytes),
            Ok((bytes, false)) => last = Some(bytes),
            Err(outcome) => return outcome,
        }
    }
    // Still being written. What was read is shown; the writer's next event
    // replaces it.
    FileRead::Bytes(last.unwrap_or_default())
}

/// The bytes, and whether the file held still while they were read.
fn read_once(path: &Path) -> Result<(Vec<u8>, bool), FileRead> {
    let before = fs::metadata(path).map_err(classify)?;
    check_kind(&before)?;
    // Non-blocking, so that a FIFO swapped in after the check above cannot
    // hang the worker; it means nothing for a regular file.
    let mut file =
        File::options().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(path).map_err(classify)?;
    let opened = file.metadata().map_err(FileRead::Failed)?;
    check_kind(&opened)?;
    if opened.len() > MAX_TEXT_BYTES {
        return Err(FileRead::TooLarge(opened.len()));
    }
    let mut bytes = Vec::with_capacity(opened.len() as usize);
    file.read_to_end(&mut bytes).map_err(FileRead::Failed)?;
    if bytes.len() as u64 > MAX_TEXT_BYTES {
        return Err(FileRead::TooLarge(bytes.len() as u64));
    }
    let after = file.metadata().map_err(FileRead::Failed)?;
    let still = StatSig::of(&opened) == StatSig::of(&after) && after.len() == bytes.len() as u64;
    Ok((bytes, still))
}

fn check_kind(meta: &Metadata) -> Result<(), FileRead> {
    let kind = meta.file_type();
    if kind.is_file() {
        Ok(())
    } else if kind.is_dir() {
        Err(FileRead::Directory)
    } else {
        debug_assert!(kind.is_fifo() || kind.is_socket() || kind.is_block_device() || kind.is_char_device());
        Err(FileRead::Special)
    }
}

fn classify(error: io::Error) -> FileRead {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => FileRead::Missing,
        _ => FileRead::Failed(error),
    }
}

/// The version of a working file: `sha256:<hex of the raw bytes>`. Computed
/// from the very bytes that are shown, so a Stage checked against it stages
/// what the person saw or nothing (G4).
pub(crate) fn content_version(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut version = String::with_capacity(7 + digest.len() * 2);
    version.push_str("sha256:");
    push_hex(&mut version, &digest);
    version
}

pub(crate) fn push_hex(out: &mut String, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0xF) as usize] as char);
    }
}

/// The version of a working file that is not there.
pub(crate) const ABSENT_VERSION: &str = "absent";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_the_sha256_of_the_raw_bytes() {
        assert_eq!(content_version(b"abc"), "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn a_fresh_file_is_never_proof_that_nothing_changed() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("f");
        fs::write(&path, "one").unwrap();
        let first = CheapSig::take(&[&path]);
        let second = CheapSig::take(&[&path]);
        assert_eq!(first.files, second.files);
        assert!(!second.proves_unchanged_since(&first), "written within the racy window");

        let settled = CheapSig { taken: first.taken + Duration::from_secs(10), ..first.clone() };
        assert!(second.proves_unchanged_since(&settled));
    }
}
