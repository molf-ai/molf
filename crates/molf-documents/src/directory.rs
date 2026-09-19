//! One directory at a time (V11, V12).
//!
//! Only the directory asked for is read — never its children, never the
//! project. Nothing is kept between calls: a portion is cut from a fresh read,
//! and the revision says whether it still belongs with the portions before it.

use std::{
    cmp::Ordering,
    fs, io,
    os::unix::{ffi::OsStrExt, fs::FileTypeExt},
    path::Path,
};

use molf_proto::{DirEntry, DirectoryListing, DirectoryStatus, EntryKind, WirePath};
use sha2::{Digest, Sha256};

use crate::{
    file::push_hex,
    paths::{Located, clean_relative, locate},
};

/// Entries per answer. A starting point until the Files spike measures it
/// (V12), chosen from the two ends: an entry is some 40–60 bytes on the wire,
/// so a portion is a message of about 50 KB — it encodes and is laid out in
/// well under a frame, and a folder of half a million files does not become
/// one 25 MB message ahead of every keystroke on the same connection. At the
/// other end, almost every real directory fits in one portion, so "Load more"
/// stays the exception it should be. This is the size of a message, not a
/// quota: every entry can still be fetched.
pub const PORTION: usize = 1000;

struct Snapshot {
    entries: Vec<DirEntry>,
    revision: String,
}

/// The first portion, or the one `continuation` names.
///
/// **A continuation against a directory that changed.** The token carries the
/// revision it was cut from. If the directory no longer has that revision the
/// answer is not the requested portion but the *first* portion of the new
/// state, with the new `revision`. The rule for the window is therefore one
/// comparison: a listing whose `revision` differs from the portions already
/// held replaces them, a listing with the same revision is appended. Portions
/// of two states are never glued (V12), and no extra round trip is spent on
/// learning that a restart is needed. `continuation_revision` lets a server
/// tell the two cases apart without parsing the token itself.
pub(crate) fn list(root: &Path, path: &Path, request: u64, continuation: Option<&str>) -> DirectoryListing {
    let mut listing =
        DirectoryListing { root: WirePath::from(root), path: WirePath::from(path), request, ..Default::default() };
    let snapshot = match snapshot(root, path) {
        Ok(snapshot) => snapshot,
        Err(status) => {
            listing.status = status;
            return listing;
        }
    };

    let start = continuation
        .and_then(parse_continuation)
        .filter(|(revision, _)| *revision == snapshot.revision)
        .map_or(0, |(_, offset)| offset.min(snapshot.entries.len()));
    let end = (start + PORTION).min(snapshot.entries.len());

    listing.status = DirectoryStatus::Ready;
    listing.continuation = (end < snapshot.entries.len()).then(|| format!("{}:{end}", snapshot.revision));
    listing.entries = snapshot.entries.into_iter().skip(start).take(end - start).collect();
    listing.revision = snapshot.revision;
    listing
}

/// The state of a directory as one comparable word: the listing's revision,
/// or the status that stands in for it. What a watched folder's polling
/// fallback compares.
pub(crate) fn state_word(root: &Path, path: &Path) -> String {
    match snapshot(root, path) {
        Ok(snapshot) => snapshot.revision,
        Err(status) => format!("{status:?}"),
    }
}

/// The revision a continuation token was cut from.
pub fn continuation_revision(token: &str) -> Option<&str> {
    parse_continuation(token).map(|(revision, _)| revision)
}

fn parse_continuation(token: &str) -> Option<(&str, usize)> {
    let (revision, offset) = token.rsplit_once(':')?;
    Some((revision, offset.parse().ok()?))
}

fn snapshot(root: &Path, path: &Path) -> Result<Snapshot, DirectoryStatus> {
    // The wire has no "refused" for a listing; a path that climbs out is an
    // error, and what matters is that nothing outside is ever listed.
    let relative = clean_relative(path).map_err(|_| DirectoryStatus::Error)?;
    if !root.is_absolute() {
        return Err(DirectoryStatus::Error);
    }
    let canonical_root = fs::canonicalize(root).map_err(|error| status_of(&error))?;
    let real = match locate(&canonical_root, &relative) {
        Located::Found(real) => real,
        Located::Missing => return Err(DirectoryStatus::Missing),
        Located::Outside => return Err(DirectoryStatus::Error),
        Located::Failed(error) => return Err(status_of(&error)),
    };
    if loops_back(&canonical_root, &relative) {
        // A link to its own ancestor: expanding it shows the same tree again,
        // one level deeper, for ever. Never expanded (V12).
        return Err(DirectoryStatus::Error);
    }

    let mut entries = Vec::new();
    for entry in fs::read_dir(&real).map_err(|error| status_of(&error))? {
        let entry = entry.map_err(|error| status_of(&error))?;
        entries.push(describe(&canonical_root, &entry));
    }
    entries.sort_by(order);

    let mut hasher = Sha256::new();
    for entry in &entries {
        hasher.update(entry.name.as_path().as_os_str().as_bytes());
        hasher.update([0, entry.kind as u8, entry.symlink as u8, entry.outside_root as u8, entry.broken as u8]);
    }
    // Names and kinds, not mtime and a count: a directory's mtime moves in
    // whole seconds on some filesystems, and a rename leaves the count alone.
    // The directory is read in full for the ordering anyway, so hashing what
    // was read costs nothing extra and changes exactly when a row would.
    let mut revision = String::new();
    push_hex(&mut revision, &hasher.finalize()[..16]);
    Ok(Snapshot { entries, revision })
}

fn describe(canonical_root: &Path, entry: &fs::DirEntry) -> DirEntry {
    let name = WirePath::new(entry.file_name());
    // From the directory record itself where the filesystem provides it: a
    // large folder must not cost one `stat` per row.
    let Ok(file_type) = entry.file_type() else {
        return DirEntry { name, kind: EntryKind::Unknown, symlink: false, outside_root: false, broken: false };
    };
    if !file_type.is_symlink() {
        return DirEntry { name, kind: kind_of(&file_type), symlink: false, outside_root: false, broken: false };
    }
    // Links are the exception and do get looked through: the kind decides
    // which group the row sorts into, and the boundary decides whether it may
    // be opened at all.
    let path = entry.path();
    match fs::canonicalize(&path) {
        Ok(real) => {
            let kind = fs::metadata(&real).map(|meta| kind_of(&meta.file_type())).unwrap_or(EntryKind::Unknown);
            DirEntry { name, kind, symlink: true, outside_root: !real.starts_with(canonical_root), broken: false }
        }
        Err(_) => DirEntry { name, kind: EntryKind::File, symlink: true, outside_root: false, broken: true },
    }
}

fn kind_of(file_type: &fs::FileType) -> EntryKind {
    if file_type.is_dir() {
        EntryKind::Directory
    } else if file_type.is_file() {
        EntryKind::File
    } else {
        debug_assert!(
            file_type.is_fifo() || file_type.is_socket() || file_type.is_block_device() || file_type.is_char_device()
        );
        EntryKind::Special
    }
}

/// Folders first, then by name (V11). "By name" is the bytes of the name with
/// ASCII letters folded, and the raw bytes to settle what folding made equal:
/// `Makefile` sits next to `main.rs` as people expect, the order is total and
/// the same on every machine, and a name that is not UTF-8 sorts like any
/// other. Locale collation and Unicode case folding are deliberately absent —
/// they would make the portions of one directory depend on the daemon's
/// environment.
fn order(a: &DirEntry, b: &DirEntry) -> Ordering {
    let file = |entry: &DirEntry| entry.kind != EntryKind::Directory;
    let (name_a, name_b) = (a.name.as_path().as_os_str().as_bytes(), b.name.as_path().as_os_str().as_bytes());
    // Compared through iterators: a folder of 100k names is sorted without an
    // allocation per comparison.
    file(a)
        .cmp(&file(b))
        .then_with(|| name_a.iter().map(u8::to_ascii_lowercase).cmp(name_b.iter().map(u8::to_ascii_lowercase)))
        .then_with(|| name_a.cmp(name_b))
}

/// Whether some link along `relative` points at a directory it lives under.
fn loops_back(canonical_root: &Path, relative: &Path) -> bool {
    let mut current = canonical_root.to_path_buf();
    for component in relative.components() {
        let container = current.clone();
        current.push(component);
        let is_link = fs::symlink_metadata(&current).map(|meta| meta.file_type().is_symlink()).unwrap_or(false);
        if is_link
            && let (Ok(target), Ok(container)) = (fs::canonicalize(&current), fs::canonicalize(&container))
            && container.starts_with(&target)
        {
            return true;
        }
    }
    false
}

fn status_of(error: &io::Error) -> DirectoryStatus {
    match error.kind() {
        io::ErrorKind::NotFound => DirectoryStatus::Missing,
        io::ErrorKind::PermissionDenied => DirectoryStatus::PermissionDenied,
        io::ErrorKind::NotADirectory => DirectoryStatus::NotDirectory,
        _ => DirectoryStatus::Error,
    }
}
