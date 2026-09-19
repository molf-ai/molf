//! `git status --porcelain=v1 -z -b`, read as bytes.
//!
//! With `-z` nothing is quoted and records end in NUL, so a name with a
//! newline, a quote or bytes that are not UTF-8 arrives exactly as it is on
//! disk. It stays bytes from here to the wire: the same name comes back in a
//! Stage, and a lossy round trip would aim that Stage at a different file (G4).

use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::PathBuf};

use molf_proto::{GitChange, GitEntry, WirePath};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub branch: Option<String>,
    pub detached: bool,
    pub entries: Vec<GitEntry>,
}

pub(crate) fn parse(output: &[u8]) -> Parsed {
    let mut parsed = Parsed::default();
    let mut records = output.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix(b"## ") {
            (parsed.branch, parsed.detached) = branch(header);
            continue;
        }
        // "XY name": two status letters, a space, at least one byte of name.
        if record.len() < 4 || record[2] != b' ' {
            continue;
        }
        let (x, y) = (record[0], record[1]);
        // A rename or a copy is two records: the new name, then the old one.
        let orig_path =
            if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') { records.next().map(path) } else { None };
        parsed.entries.push(GitEntry {
            path: path(&record[3..]),
            orig_path,
            index: change(x),
            worktree: change(y),
            conflicted: conflicted(x, y),
        });
    }
    parsed
}

fn path(bytes: &[u8]) -> WirePath {
    WirePath(PathBuf::from(OsStr::from_bytes(bytes)))
}

/// The header is not translated in porcelain mode, so these are stable strings
/// and not somebody's locale.
fn branch(header: &[u8]) -> (Option<String>, bool) {
    let header = String::from_utf8_lossy(header);
    if header.starts_with("HEAD (no branch)") {
        return (None, true);
    }
    let name = header
        .strip_prefix("No commits yet on ")
        // What git before 2.15 called the same thing.
        .or_else(|| header.strip_prefix("Initial commit on "))
        .unwrap_or(&header);
    // "main...origin/main [ahead 1]". A ref name cannot contain "..", so the
    // first "..." is the separator and never part of the branch.
    let name = name.split("...").next().unwrap_or(name);
    (Some(name.to_string()), false)
}

fn change(letter: u8) -> GitChange {
    match letter {
        b' ' => GitChange::Unmodified,
        b'M' => GitChange::Modified,
        b'A' => GitChange::Added,
        b'D' => GitChange::Deleted,
        b'R' => GitChange::Renamed,
        b'C' => GitChange::Copied,
        b'T' => GitChange::TypeChanged,
        b'?' => GitChange::Untracked,
        b'!' => GitChange::Ignored,
        b'U' => GitChange::Unmerged,
        _ => GitChange::Unknown,
    }
}

/// The seven unmerged pairs of `git status`: either side is `U`, or both sides
/// added or both deleted the same path.
fn conflicted(x: u8, y: u8) -> bool {
    x == b'U' || y == b'U' || (x == b'A' && y == b'A') || (x == b'D' && y == b'D')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(parsed: &Parsed) -> Vec<String> {
        parsed.entries.iter().map(|entry| entry.path.display()).collect()
    }

    #[test]
    fn columns_renames_and_conflicts() {
        let out = b"## main...origin/main [ahead 1]\0M  a.rs\0 M b.rs\0?? c.rs\0R  new.rs\0old.rs\0UU both.rs\0AA added.rs\0MM half.rs\0";
        let parsed = parse(out);
        assert_eq!(parsed.branch.as_deref(), Some("main"));
        assert!(!parsed.detached);
        assert_eq!(names(&parsed), ["a.rs", "b.rs", "c.rs", "new.rs", "both.rs", "added.rs", "half.rs"]);
        let by_name = |name: &str| parsed.entries.iter().find(|e| e.path.display() == name).unwrap();
        assert_eq!(by_name("new.rs").orig_path, Some(WirePath::from("old.rs")));
        assert_eq!(by_name("new.rs").index, GitChange::Renamed);
        assert!(by_name("both.rs").conflicted && by_name("added.rs").conflicted);
        assert!(!by_name("both.rs").is_staged() && by_name("both.rs").is_changed());
        assert!(by_name("half.rs").is_staged() && by_name("half.rs").is_changed(), "one file, both sections");
        assert!(!by_name("c.rs").is_staged() && by_name("c.rs").is_changed());
    }

    #[test]
    fn unborn_and_detached_heads() {
        assert_eq!(parse(b"## No commits yet on trunk\0").branch.as_deref(), Some("trunk"));
        assert_eq!(parse(b"## Initial commit on trunk\0").branch.as_deref(), Some("trunk"));
        let detached = parse(b"## HEAD (no branch)\0 M a\0");
        assert_eq!((detached.branch.clone(), detached.detached), (None, true));
        assert_eq!(names(&detached), ["a"]);
    }

    #[test]
    fn names_are_bytes() {
        let out = b"?? line\nbreak\0?? \xff\xfe.txt\0?? -dash\0?? :(glob)*.txt\0";
        let parsed = parse(out);
        assert_eq!(parsed.entries.len(), 4);
        assert_eq!(parsed.entries[0].path.as_path().as_os_str().as_bytes(), b"line\nbreak");
        assert_eq!(parsed.entries[1].path.as_path().as_os_str().as_bytes(), b"\xff\xfe.txt");
        assert_eq!(parsed.entries[3].path.display(), ":(glob)*.txt");
    }
}
