//! The two sides of a diff, read against one base (V3, G3 "Источники diff").

use std::{
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::AtomicUsize,
};

use molf_proto::{CallError, DiffOp, DiffSide, DiffSideBody, DiffSideLabel, TextBody};
use similar::{Algorithm, DiffTag, TextDiff};

use crate::{
    decode::{Decoded, decode},
    file::{ABSENT_VERSION, FileRead, MAX_TEXT_BYTES, StatSig, content_version, read_regular},
    git::{Entry, EntryKind, Git},
    highlight::highlight,
    language,
};

/// How often the pair is re-read when its base moved in between. A base that
/// is still moving after this is a rebase or a commit in flight; the document
/// stays stale and comes back once things settle, instead of spinning here.
const BASE_ATTEMPTS: usize = 3;

pub(crate) struct Side {
    pub content_version: String,
    pub label: DiffSideLabel,
    /// Blob id; `sha256:…` for a working file; empty when absent.
    pub version: String,
    pub absent: bool,
    pub binary: bool,
    pub size: u64,
    text: Option<(String, &'static str)>,
    too_large: bool,
}

impl Side {
    fn absent(label: DiffSideLabel) -> Self {
        Self { content_version: ABSENT_VERSION.to_string(), label, version: String::new(), absent: true, binary: false, size: 0, text: None, too_large: false }
    }

    /// Present, with nothing to show as text: a submodule's commit id.
    fn opaque(label: DiffSideLabel, version: String) -> Self {
        Self { content_version: String::new(), label, version, absent: false, binary: true, size: 0, text: None, too_large: false }
    }

    fn oversized(label: DiffSideLabel, size: u64) -> Self {
        Self { content_version: String::new(), label, version: String::new(), absent: false, binary: false, size, text: None, too_large: true }
    }

    fn from_bytes(label: DiffSideLabel, version: String, bytes: Vec<u8>) -> Self {
        let size = bytes.len() as u64;
        let mut side = Self { content_version: content_version(&bytes), label, version, absent: false, binary: false, size, text: None, too_large: false };
        if size > MAX_TEXT_BYTES {
            side.too_large = true;
            return side;
        }
        match decode(bytes) {
            Decoded::Text { text, encoding } if text.len() as u64 <= MAX_TEXT_BYTES => {
                side.text = Some((text, encoding))
            }
            Decoded::Text { .. } => side.too_large = true,
            // Shown as a side without text. Which of the reasons it was does
            // not change what a person can do with a diff of it.
            Decoded::Unsupported { .. } => side.binary = true,
        }
        side
    }

    fn text(&self) -> &str {
        self.text.as_ref().map_or("", |(text, _)| text)
    }

    /// What identifies this side in a document's fingerprint.
    pub fn identity(&self) -> (String, bool, bool) {
        (self.version.clone(), self.absent, self.binary)
    }
}

pub(crate) enum DiffRead {
    Sides {
        old: Side,
        new: Side,
    },
    TooLarge(u64),
    /// The base did not hold still for `BASE_ATTEMPTS` reads.
    Moving,
    Failed(CallError),
}

pub(crate) struct DiffTarget<'a> {
    pub canonical_root: &'a Path,
    pub path: &'a Path,
    pub orig_path: Option<&'a Path>,
    pub side: DiffSide,
    /// Where the working file is, if its directory exists inside the root.
    pub working_file: Option<PathBuf>,
}

/// Both sides, or nothing. A new side is never put next to an old one: what
/// the sides were read against is captured before and after, and a pair whose
/// base moved in between is thrown away and read again (V3).
///
/// Content itself cannot be torn — a blob is fetched by the id that was
/// captured, and the working file's version is the hash of the bytes shown —
/// so the check only has to establish that the two ids belonged to one moment.
pub(crate) fn read_sides(target: &DiffTarget<'_>) -> DiffRead {
    let git = Git::new(target.canonical_root);
    let old_path = target.orig_path.unwrap_or(target.path);
    for _ in 0..BASE_ATTEMPTS {
        let attempt = match target.side {
            DiffSide::Staged => read_staged(&git, old_path, target.path),
            DiffSide::Changes => read_changes(&git, old_path, target.working_file.as_deref()),
        };
        match attempt {
            Ok(Some((old, new))) => {
                if let Some(side) = [&old, &new].into_iter().find(|side| side.too_large) {
                    return DiffRead::TooLarge(side.size);
                }
                return DiffRead::Sides { old, new };
            }
            Ok(None) => continue,
            Err(error) => return DiffRead::Failed(error),
        }
    }
    DiffRead::Moving
}

/// HEAD blob ↔ index blob. `None` when HEAD or the index entry moved.
fn read_staged(git: &Git, old_path: &Path, path: &Path) -> Result<Option<(Side, Side)>, CallError> {
    let head = git.head_commit()?;
    // Looked up in the commit that was captured, not in whatever HEAD is by
    // now: the old side is consistent with `head` by construction.
    let old_entry = match &head {
        Some(commit) => git.tree_entry(commit, old_path)?,
        None => None,
    };
    let new_entry = git.index_entry(path)?;

    let old = blob_side(git, DiffSideLabel::Head, old_entry.as_ref())?;
    let new = blob_side(git, DiffSideLabel::Index, new_entry.as_ref())?;

    let held = git.head_commit()? == head && git.index_entry(path)? == new_entry;
    Ok(held.then_some((old, new)))
}

/// Index blob ↔ working file. `None` when the index entry or the file moved.
fn read_changes(git: &Git, old_path: &Path, working_file: Option<&Path>) -> Result<Option<(Side, Side)>, CallError> {
    let old_entry = git.index_entry(old_path)?;
    let before = working_file.and_then(StatSig::of_path);

    let new = working_side(working_file)?;
    let old = blob_side(git, DiffSideLabel::Index, old_entry.as_ref())?;

    let held = git.index_entry(old_path)? == old_entry && working_file.and_then(StatSig::of_path) == before;
    Ok(held.then_some((old, new)))
}

fn blob_side(git: &Git, label: DiffSideLabel, entry: Option<&Entry>) -> Result<Side, CallError> {
    match entry {
        None => Ok(Side::absent(label)),
        Some(Entry { oid, kind: EntryKind::Gitlink }) => Ok(Side::opaque(label, oid.clone())),
        Some(Entry { oid, kind: EntryKind::Blob }) => Ok(Side::from_bytes(label, oid.clone(), git.blob(oid)?)),
    }
}

/// The working file the way git sees it: a link is the text of its target
/// and is never followed, and anything that is neither a file nor a link is
/// not there as far as the index is concerned.
fn working_side(path: Option<&Path>) -> Result<Side, CallError> {
    let label = DiffSideLabel::Worktree;
    let Some(path) = path else { return Ok(Side::absent(label)) };
    let Ok(meta) = fs::symlink_metadata(path) else { return Ok(Side::absent(label)) };
    if meta.file_type().is_symlink() {
        let target = fs::read_link(path).map_err(|error| crate::read::io_failure(&error))?;
        let bytes = target.as_os_str().as_bytes().to_vec();
        return Ok(Side::from_bytes(label, content_version(&bytes), bytes));
    }
    if !meta.file_type().is_file() {
        return Ok(Side::absent(label));
    }
    match read_regular(path) {
        FileRead::Bytes(bytes) => Ok(Side::from_bytes(label, content_version(&bytes), bytes)),
        FileRead::Missing | FileRead::Directory | FileRead::Special => Ok(Side::absent(label)),
        FileRead::TooLarge(size) => Ok(Side::oversized(label, size)),
        FileRead::Failed(error) => Err(crate::read::io_failure(&error)),
    }
}

/// The working file's version as `captured()` reports it.
pub(crate) fn worktree_version(side: &Side) -> String {
    if side.absent { ABSENT_VERSION.to_string() } else { side.version.clone() }
}

pub(crate) struct DiffBody {
    pub old: DiffSideBody,
    pub new: DiffSideBody,
    pub ops: Vec<DiffOp>,
    pub language: &'static str,
}

/// `None` when cancelled.
pub(crate) fn build_body(
    path: &Path,
    language_override: Option<&str>,
    old: Side,
    new: Side,
    cancel: &AtomicUsize,
) -> Option<DiffBody> {
    // One language for both sides: they are versions of one file, and the
    // newer text is the better witness of what that file is.
    let witness = if new.text.is_some() { new.text() } else { old.text() };
    let language = language::resolve(language_override, path, witness);

    // Binary on either side: there is no line to compare (V3).
    let ops = if old.binary || new.binary { Vec::new() } else { line_ops(old.text(), new.text()) };
    let old = side_body(old, language, cancel)?;
    let new = side_body(new, language, cancel)?;
    Some(DiffBody { old, new, ops, language })
}

fn side_body(side: Side, language: &str, cancel: &AtomicUsize) -> Option<DiffSideBody> {
    let text = match side.text {
        Some((text, encoding)) => {
            let highlights = highlight(language, &text, cancel)?;
            Some(TextBody {
                text,
                encoding: encoding.to_string(),
                kinds: highlights.kinds,
                highlights: highlights.ranges,
            })
        }
        None => None,
    };
    Some(DiffSideBody {
        label: side.label,
        version: side.version,
        absent: side.absent,
        binary: side.binary,
        size: side.size,
        text,
    })
}

/// A line ends after each `\n`, and what follows the last one is a line if it
/// is not empty. `\r` stays inside its line. The window must cut lines the
/// same way, which is why this is not left to the diff library: `similar`
/// also breaks at a lone `\r`, and its line numbers would then point at
/// different text on the two ends of the wire.
fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

pub(crate) fn line_ops(old: &str, new: &str) -> Vec<DiffOp> {
    let (old, new) = (lines(old), lines(new));
    // Myers, because it is what `git diff` shows by default and the person
    // will compare the two. No deadline: there is no timeout to approximate
    // under until a measurement asks for one (A20).
    let diff = TextDiff::configure().algorithm(Algorithm::Myers).diff_slices(&old, &new);
    diff.ops()
        .iter()
        .map(|op| {
            let (tag, old, new) = op.as_tag_tuple();
            let tag = match tag {
                DiffTag::Equal => 0,
                DiffTag::Delete => 1,
                DiffTag::Insert => 2,
                DiffTag::Replace => 3,
            };
            // Line counts fit: there are no more lines than bytes.
            DiffOp(tag, old.start as u32, old.len() as u32, new.start as u32, new.len() as u32)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_count_lines_the_way_the_window_cuts_them() {
        assert_eq!(
            line_ops("a\nb\nc\n", "a\nB\nc\n"),
            vec![DiffOp(0, 0, 1, 0, 1), DiffOp(3, 1, 1, 1, 1), DiffOp(0, 2, 1, 2, 1)]
        );
        assert_eq!(line_ops("", "x\ny\n"), vec![DiffOp(2, 0, 0, 0, 2)]);
        assert_eq!(line_ops("x\ny", ""), vec![DiffOp(1, 0, 2, 0, 0)]);
        // A lone `\r` does not end a line, and a missing final newline is a
        // change of the last line.
        assert_eq!(line_ops("a\rb\n", "a\rb\n"), vec![DiffOp(0, 0, 1, 0, 1)]);
        assert_eq!(line_ops("a\n", "a"), vec![DiffOp(3, 0, 1, 0, 1)]);
    }
}
