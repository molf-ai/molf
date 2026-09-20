//! Stage, Unstage and Commit (G4).
//!
//! ## What Stage guarantees, and how
//!
//! The invariant: what lands in the index is the content that was captured
//! when the action ran, or the action is rejected — and whatever an agent
//! writes to the file afterwards stays unstaged. `git add` cannot give that:
//! it reads the file whenever it gets to it, so "check, then add" stages
//! whatever is there a moment after the check.
//!
//! So the working file is read exactly once, by us. The same bytes that are
//! compared against what the person reviewed are streamed into `git
//! hash-object -w --path=<p> --stdin` — git applies the clean filters, CRLF
//! conversion and `working-tree-encoding` that `--path` selects, exactly as
//! `add` would — and the index entry is then pointed at the resulting blob
//! with `update-index --index-info`. The file is never looked at again, so a
//! later write has nothing to race with. All paths of one action go to a
//! single `update-index` against our locked copy, then one rename publishes
//! all of them or none. The main index lock spans validation and capture.
//!
//! ## What remains open, honestly
//!
//! * The read itself is not atomic. A writer that is halfway through the file
//!   while we stream it gives us a torn copy. Against reviewed content
//!   (`Expected::Content`) a torn copy fails the hash and the action is
//!   `stale`; from the list (`Expected::StatusRevision`) there is no hash to
//!   fail, and the torn copy is staged — the same thing `git add` does in that
//!   moment. The file on disk is not harmed and status shows it as modified.
//! * HEAD has its own ref transaction; the index lock cannot freeze it.
//!   Commit checks the expected HEAD before starting Git and reports ambiguous
//!   outcomes as unknown. It never retries a commit.

use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};

use molf_proto::{CallError, ErrorCode, GitOutcome, RefusedReason};
use sha2::{Digest, Sha256};

use crate::{
    CommitRequest, Expected, StageRequest,
    layout::{self, Layout},
    run::{Finished, Git, args, joined, trimmed},
};

/// How many bytes of paths go on one command line. Linux gives a process
/// about 2 MiB for arguments and environment together and 128 KiB for a single
/// argument; this stays far below both, and a longer list is simply asked
/// about in several commands. Only the read-only lookups take paths as
/// arguments — the writes take theirs on stdin, in one process, so that they
/// stay all-or-nothing however long the list is.
const ARGV_PATH_BYTES: usize = 64 * 1024;

/// Captures run side by side, because each is a `git hash-object` process and
/// a list of a thousand files would otherwise wait for them one at a time.
/// The bound is courtesy to the machine, not a limit on the list.
const CAPTURE_THREADS: usize = 8;

const ABSENT: &str = "absent";

const MODE_FILE: u32 = 0o100644;
const MODE_EXECUTABLE: u32 = 0o100755;
const MODE_SYMLINK: u32 = 0o120000;
const MODE_GITLINK: u32 = 0o160000;

/// The name of raw bytes as the documents service spells it (G4).
pub fn content_hash(bytes: &[u8]) -> String {
    spell(Sha256::digest(bytes).as_slice())
}

fn spell(digest: &[u8]) -> String {
    let mut text = String::from("sha256:");
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

fn unsupported(message: impl Into<String>) -> CallError {
    CallError::new(ErrorCode::Unsupported).with_message(message)
}

fn stale(message: impl Into<String>) -> CallError {
    CallError::new(ErrorCode::Stale).with_message(message)
}

/// The worktree the action was aimed at, if it is still that worktree.
fn target(root: &Path, identity: &str) -> Result<Layout, CallError> {
    let layout = layout::layout(root).map_err(|_| stale("the worktree is gone or is no longer a repository"))?;
    if layout.identity != identity {
        return Err(CallError::mismatch(ErrorCode::Stale, identity, &layout.identity));
    }
    if layout::in_progress(&layout.git_dir).is_some() {
        return Err(CallError::refused(RefusedReason::Conflicted));
    }
    Ok(layout)
}

/// A request path as git names it: relative to the root, `/`-separated, with
/// no way out of the worktree and no way into `.git`.
fn relative(root: &Path, path: &Path) -> Result<PathBuf, CallError> {
    let path = if path.is_absolute() {
        path.strip_prefix(root).map_err(|_| CallError::refused(RefusedReason::OutsideRoot))?
    } else {
        path
    };
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) if name == ".git" => {
                return Err(CallError::refused(RefusedReason::OutsideRoot));
            }
            Component::Normal(name) => clean.push(name),
            Component::CurDir => {}
            _ => return Err(CallError::refused(RefusedReason::OutsideRoot)),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(unsupported("a whole worktree is not a path to stage"));
    }
    Ok(clean)
}

fn paths_of(request: &StageRequest) -> Result<Vec<PathBuf>, CallError> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for path in &request.paths {
        let path = relative(&request.root, path)?;
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }
    if paths.is_empty() {
        return Err(unsupported("no paths"));
    }
    Ok(paths)
}

/// What was reviewed, per path. `None` for an action from the list, which is
/// checked against the status revision before it gets here.
fn reviewed(request: &StageRequest, paths: &[PathBuf]) -> Result<Option<HashMap<PathBuf, String>>, CallError> {
    let pairs = match &request.expected {
        Expected::Content(pairs) | Expected::Document { paths: pairs, .. } => pairs,
        _ => return Ok(None),
    };
    let mut map = HashMap::new();
    for (path, hash) in pairs {
        map.insert(relative(&request.root, path)?, hash.clone());
    }
    if let Some(missing) = paths.iter().find(|path| !map.contains_key(*path)) {
        return Err(unsupported(format!("no reviewed content was named for {}", missing.display())));
    }
    Ok(Some(map))
}

#[derive(Debug, Clone)]
struct IndexEntry {
    mode: u32,
    oid: String,
    stage: u8,
}

fn chunks(paths: &[PathBuf]) -> Vec<&[PathBuf]> {
    let mut chunks = Vec::new();
    let (mut start, mut bytes) = (0, 0);
    for (position, path) in paths.iter().enumerate() {
        let length = path.as_os_str().len() + 1;
        if bytes + length > ARGV_PATH_BYTES && position > start {
            chunks.push(&paths[start..position]);
            (start, bytes) = (position, 0);
        }
        bytes += length;
    }
    chunks.push(&paths[start..]);
    chunks
}

fn with_paths<'a>(fixed: &'a [&'a str], paths: &'a [PathBuf]) -> Vec<&'a OsStr> {
    let mut all = args(fixed);
    all.push(OsStr::new("--"));
    all.extend(paths.iter().map(|path| path.as_os_str()));
    all
}

/// `ls-files -s` for exactly these paths. A literal pathspec still matches
/// everything under a folder of that name, so the answer is filtered back to
/// the names that were asked for.
fn index_entries(git: &Git, paths: &[PathBuf]) -> Result<HashMap<PathBuf, Vec<IndexEntry>>, CallError> {
    let mut found: HashMap<PathBuf, Vec<IndexEntry>> = HashMap::new();
    for chunk in chunks(paths) {
        let finished = git.read(&with_paths(&["ls-files", "-s", "-z"], chunk))?;
        if !finished.ok() {
            return Err(finished.failure("git ls-files"));
        }
        for record in finished.stdout.split(|byte| *byte == 0).filter(|record| !record.is_empty()) {
            // "<mode> <oid> <stage>\t<path>"
            let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                continue;
            };
            let head = String::from_utf8_lossy(&record[..tab]);
            let mut fields = head.split(' ');
            let (Some(mode), Some(oid), Some(stage)) = (fields.next(), fields.next(), fields.next()) else {
                continue;
            };
            let path = PathBuf::from(OsStr::from_bytes(&record[tab + 1..]));
            found.entry(path).or_default().push(IndexEntry {
                mode: u32::from_str_radix(mode, 8).unwrap_or(0),
                oid: oid.to_string(),
                stage: stage.parse().unwrap_or(0),
            });
        }
    }
    Ok(found)
}

/// One line of `update-index --index-info`.
enum Line {
    Set { mode: u32, oid: String },
    Remove,
}

fn apply(git: &Git, lines: &[(PathBuf, Line)]) -> Result<(), CallError> {
    let zero_oid = match lines.iter().find_map(|(_, line)| match line {
        Line::Set { oid, .. } => Some(oid.len()),
        Line::Remove => None,
    }) {
        Some(length) => "0".repeat(length),
        // Only removals: nothing told us how long an object name is here.
        None => {
            let finished = git.read(&args(&["rev-parse", "--show-object-format"]))?;
            "0".repeat(if trimmed(&finished.stdout) == "sha256" { 64 } else { 40 })
        }
    };
    let mut input = Vec::new();
    for (path, line) in lines {
        match line {
            Line::Set { mode, oid } => input.extend_from_slice(format!("{mode:o} {oid}\t").as_bytes()),
            // Mode zero is how this format spells "remove the entry".
            Line::Remove => input.extend_from_slice(format!("0 {zero_oid}\t").as_bytes()),
        }
        input.extend_from_slice(path.as_os_str().as_bytes());
        input.push(0);
    }
    let mut feed = |stdin: &mut dyn Write| stdin.write_all(&input);
    // `-z` before `--index-info`: update-index acts on its options in order,
    // and `--index-info` reads stdin the moment it is reached. `--replace`
    // lets a file take the place of a folder of the same name and back.
    let finished = git.write(&args(&["update-index", "--add", "--replace", "-z", "--index-info"]), Some(&mut feed))?;
    finished.fed.as_ref().map_err(|error| CallError::failed(format!("writing to git update-index: {error}")))?;
    if !finished.ok() {
        return Err(finished.failure("git update-index"));
    }
    Ok(())
}

/// Git owns the index format; we own exclusion and the final publication.
/// Using the lock as an alternate index lets plumbing update it with its own
/// `index.lock.lock` while ordinary writers still see our `index.lock`.
struct IndexTransaction {
    index: PathBuf,
    lock: PathBuf,
    retain: bool,
}

impl IndexTransaction {
    fn begin(git: &Git, root: &Path, identity: &str, expected: Option<&str>) -> Result<(Self, Git), CallError> {
        let layout = target(root, identity)?;
        let index = layout.git_dir.join("index");
        let lock = layout.git_dir.join("index.lock");
        let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(&lock).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                CallError::refused(RefusedReason::Busy)
            } else {
                CallError::failed(format!("cannot lock the index: {error}"))
            }
        })?;
        let transaction = Self { index, lock, retain: false };
        // Recheck after taking the lock: a competing add may have completed
        // after the list was published but before this worker started.
        target(root, identity)?;
        if let Some(expected) = expected {
            let actual = layout::index_version(&layout.git_dir);
            if actual != expected {
                return Err(CallError::mismatch(ErrorCode::Stale, expected, actual));
            }
        }
        let present = match std::fs::File::open(&transaction.index) {
            Ok(mut input) => {
                io::copy(&mut input, &mut output)
                    .map_err(|error| CallError::failed(format!("cannot copy the index: {error}")))?;
                true
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(CallError::failed(format!("cannot read the index: {error}"))),
        };
        drop(output);
        let isolated = git.with_index(transaction.lock.clone());
        if !present {
            let initialized = isolated.write(&args(&["read-tree", "--empty"]), None)?;
            if !initialized.ok() {
                return Err(initialized.failure("git read-tree"));
            }
        }
        Ok((transaction, isolated))
    }

    fn publish(mut self) -> Result<(), CallError> {
        std::fs::File::open(&self.lock)
            .and_then(|file| file.sync_all())
            .and_then(|()| std::fs::rename(&self.lock, &self.index))
            .map_err(|error| CallError::failed(format!("cannot publish the index: {error}")))?;
        self.retain = true;
        Ok(())
    }
}

impl Drop for IndexTransaction {
    fn drop(&mut self) {
        if !self.retain {
            // Only a lock successfully created by this transaction is owned.
            let _ = std::fs::remove_file(&self.lock);
        }
    }
}

// ---- stage --------------------------------------------------------------

pub(crate) fn stage(git: &Git, request: &StageRequest, expected_index: Option<&str>) -> Result<(), CallError> {
    let (transaction, isolated) = IndexTransaction::begin(git, &request.root, &request.identity, expected_index)?;
    let git = &isolated;
    let paths = paths_of(request)?;
    let reviewed = reviewed(request, &paths)?;
    let index = index_entries(git, &paths)?;
    for path in &paths {
        let entries = index.get(path).map(Vec::as_slice).unwrap_or_default();
        if entries.iter().any(|entry| entry.stage != 0) {
            return Err(CallError::refused(RefusedReason::Conflicted));
        }
        if entries.iter().any(|entry| entry.mode == MODE_GITLINK) {
            return Err(unsupported(format!("{} is a submodule; stage it from the terminal", path.display())));
        }
    }
    let trust_mode = trusts_file_mode(git)?;

    let capture_one = |path: &PathBuf| -> Result<Line, CallError> {
        let known_mode = index.get(path).and_then(|entries| entries.first()).map(|entry| entry.mode);
        let expected = reviewed.as_ref().and_then(|map| map.get(path)).map(String::as_str);
        let line = capture(git, path, expected, trust_mode, known_mode)?;
        // Deleted from the worktree and unknown to the index: there is nothing
        // this Stage could mean. The list it was pressed in is out of date.
        if matches!(line, Line::Remove) && known_mode.is_none() {
            return Err(stale(format!("{} is neither in the worktree nor in the index", path.display())));
        }
        Ok(line)
    };
    let threads = CAPTURE_THREADS.min(paths.len());
    let share = paths.len().div_ceil(threads);
    let captured: Vec<Result<Vec<Line>, CallError>> = std::thread::scope(|scope| {
        let workers: Vec<_> = paths
            .chunks(share)
            .map(|chunk| scope.spawn(|| chunk.iter().map(&capture_one).collect::<Result<Vec<_>, _>>()))
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap_or_else(|_| Err(CallError::failed("a capture thread panicked"))))
            .collect()
    });
    let mut lines = Vec::with_capacity(paths.len());
    for chunk in captured {
        lines.extend(chunk?);
    }
    apply(git, &paths.into_iter().zip(lines).collect::<Vec<_>>())?;
    transaction.publish()
}

/// `core.fileMode=false` says the filesystem's executable bit means nothing
/// (FAT, some network mounts). `add` then keeps the mode the index already
/// has, and so do we.
fn trusts_file_mode(git: &Git) -> Result<bool, CallError> {
    let finished = git.read(&args(&["config", "--type=bool", "--get", "core.fileMode"]))?;
    Ok(trimmed(&finished.stdout) != "false")
}

/// Reads the working file once and turns it into a blob. See the module docs.
fn capture(
    git: &Git,
    path: &Path,
    expected: Option<&str>,
    trust_mode: bool,
    known_mode: Option<u32>,
) -> Result<Line, CallError> {
    let absolute = git.root().join(path);
    // Git refuses a path "beyond a symbolic link", and `update-index` with a
    // ready blob would not notice: the entry would name a file that does not
    // exist in the tree git sees.
    let mut above = git.root().to_path_buf();
    if let Some(folder) = path.parent() {
        for component in folder.components() {
            above.push(component);
            match std::fs::symlink_metadata(&above) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(unsupported(format!("{} is beyond a symbolic link", path.display())));
                }
                _ => {}
            }
        }
    }

    let meta = match std::fs::symlink_metadata(&absolute) {
        Ok(meta) => meta,
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
            return match expected {
                None | Some(ABSENT) => Ok(Line::Remove),
                Some(_) => Err(stale(format!("{} was deleted after it was reviewed", path.display()))),
            };
        }
        Err(error) => return Err(CallError::failed(format!("{}: {error}", path.display()))),
    };
    if expected == Some(ABSENT) {
        return Err(stale(format!("{} was reviewed as deleted and exists", path.display())));
    }

    if meta.file_type().is_symlink() {
        // A link is stored as its text, unfiltered; the reviewed content of a
        // link is that text too.
        let text = std::fs::read_link(&absolute)
            .map_err(|error| CallError::failed(format!("{}: {error}", path.display())))?
            .into_os_string()
            .into_vec();
        if let Some(expected) = expected
            && content_hash(&text) != expected
        {
            return Err(stale(format!("{} changed after it was reviewed", path.display())));
        }
        let mut feed = |stdin: &mut dyn Write| stdin.write_all(&text);
        let finished = git.write(&args(&["hash-object", "-w", "--no-filters", "--stdin"]), Some(&mut feed))?;
        return Ok(Line::Set { mode: MODE_SYMLINK, oid: blob(path, finished)? });
    }
    if meta.is_dir() {
        return Err(unsupported(format!(
            "{} is a folder (a nested repository or a submodule); stage it from the terminal",
            path.display()
        )));
    }
    if !meta.is_file() {
        return Err(unsupported(format!("{} is not a regular file", path.display())));
    }

    // O_NOFOLLOW: between the look above and this open the file may have been
    // swapped for a link to anything on the disk.
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&absolute)
        .map_err(|error| stale(format!("{} changed while it was being captured: {error}", path.display())))?;
    // The mode of what was opened, not of what was looked at before.
    let opened = file.metadata().map_err(|error| CallError::failed(format!("{}: {error}", path.display())))?;
    let mode = match (trust_mode, known_mode) {
        (true, _) if opened.mode() & 0o100 != 0 => MODE_EXECUTABLE,
        (true, _) => MODE_FILE,
        (false, Some(known @ (MODE_FILE | MODE_EXECUTABLE))) => known,
        (false, _) => MODE_FILE,
    };

    let mut hasher = Sha256::new();
    let mut feed = |stdin: &mut dyn Write| -> io::Result<()> {
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                return Ok(());
            }
            hasher.update(&buffer[..read]);
            stdin.write_all(&buffer[..read])?;
        }
    };
    let finished = git.write(
        &[OsStr::new("hash-object"), OsStr::new("-w"), &joined("--path=", path.as_os_str()), OsStr::new("--stdin")],
        Some(&mut feed),
    )?;
    let oid = blob(path, finished)?;
    // Checked after the blob is written: the bytes are hashed as they stream,
    // so the file is read once and never held in memory whole. A mismatch
    // leaves an unreferenced blob behind, which `git gc` collects.
    if let Some(expected) = expected
        && spell(hasher.finalize().as_slice()) != expected
    {
        return Err(stale(format!("{} changed after it was reviewed", path.display())));
    }
    Ok(Line::Set { mode, oid })
}

fn blob(path: &Path, finished: Finished) -> Result<String, CallError> {
    finished.fed.as_ref().map_err(|error| CallError::failed(format!("reading {}: {error}", path.display())))?;
    if !finished.ok() {
        // A clean filter that is configured and missing ends up here.
        return Err(finished.failure("git hash-object"));
    }
    let oid = trimmed(&finished.stdout);
    if oid.is_empty() || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CallError::failed(format!("git hash-object answered {oid:?}")));
    }
    Ok(oid)
}

// ---- unstage ------------------------------------------------------------

/// Puts HEAD's entry back into the index, or removes the entry when HEAD has
/// none (and always on an unborn branch) — `git reset -q -- <path>` done with
/// plumbing, so that the paths are data on stdin and not patterns on a command
/// line. The working file is not touched.
pub(crate) fn unstage(git: &Git, request: &StageRequest, expected_index: Option<&str>) -> Result<(), CallError> {
    let (transaction, isolated) = IndexTransaction::begin(git, &request.root, &request.identity, expected_index)?;
    let git = &isolated;
    let paths = paths_of(request)?;
    let reviewed = reviewed(request, &paths)?;
    let index = index_entries(git, &paths)?;
    for path in &paths {
        let entries = index.get(path).map(Vec::as_slice).unwrap_or_default();
        if entries.iter().any(|entry| entry.stage != 0) {
            return Err(CallError::refused(RefusedReason::Conflicted));
        }
        if entries.iter().any(|entry| entry.mode == MODE_GITLINK) {
            return Err(unsupported(format!("{} is a submodule; unstage it from the terminal", path.display())));
        }
        // From a Staged diff the reviewed side is the index, so that is what
        // is compared: the blob's raw bytes, or "absent" for a staged deletion.
        if let Some(expected) = reviewed.as_ref().and_then(|map| map.get(path)) {
            let actual = match entries.first() {
                None => ABSENT.to_string(),
                Some(entry) => {
                    let finished = git.read(&args(&["cat-file", "blob", &entry.oid]))?;
                    if !finished.ok() {
                        return Err(finished.failure("git cat-file"));
                    }
                    content_hash(&finished.stdout)
                }
            };
            if &actual != expected {
                return Err(stale(format!("the staged {} changed after it was reviewed", path.display())));
            }
        }
    }

    let asked: HashSet<&PathBuf> = paths.iter().collect();
    let mut in_head: HashMap<PathBuf, (u32, String)> = HashMap::new();
    let current_head = head(git)?;
    if let Expected::Document { head: expected, .. } = &request.expected {
        if &current_head != expected { return Err(stale("HEAD changed after the diff was reviewed")); }
    }
    if let Some(commit) = current_head {
        for chunk in chunks(&paths) {
            let finished = git.read(&with_paths(&["ls-tree", "-z", &commit], chunk))?;
            if !finished.ok() {
                return Err(finished.failure("git ls-tree"));
            }
            for record in finished.stdout.split(|byte| *byte == 0).filter(|record| !record.is_empty()) {
                // "<mode> <type> <oid>\t<path>"
                let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                    continue;
                };
                let head = String::from_utf8_lossy(&record[..tab]);
                let mut fields = head.split(' ');
                let (Some(mode), Some(kind), Some(oid)) = (fields.next(), fields.next(), fields.next()) else {
                    continue;
                };
                let path = PathBuf::from(OsString::from_vec(record[tab + 1..].to_vec()));
                // A literal pathspec still matches everything under a folder
                // of that name; only the names that were asked for count.
                if !asked.contains(&path) {
                    continue;
                }
                if kind != "blob" {
                    return Err(unsupported(format!(
                        "{} is a {kind} in HEAD; unstage it from the terminal",
                        path.display()
                    )));
                }
                in_head.insert(path, (u32::from_str_radix(mode, 8).unwrap_or(MODE_FILE), oid.to_string()));
            }
        }
    }
    let lines: Vec<(PathBuf, Line)> = paths
        .into_iter()
        .map(|path| {
            let line = match in_head.remove(&path) {
                Some((mode, oid)) => Line::Set { mode, oid },
                None => Line::Remove,
            };
            (path, line)
        })
        .collect();
    apply(git, &lines)?;
    transaction.publish()
}

// ---- commit -------------------------------------------------------------

/// The commit HEAD resolves to; `None` on an unborn branch.
pub(crate) fn head(git: &Git) -> Result<Option<String>, CallError> {
    let finished = git.read(&args(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]))?;
    let oid = trimmed(&finished.stdout);
    match finished.status.code() {
        Some(0) if !oid.is_empty() => Ok(Some(oid)),
        // `--quiet --verify` answers "no such commit" with exit 1 and silence.
        Some(1) if finished.stderr.is_empty() => Ok(None),
        _ => Err(finished.failure("git rev-parse HEAD")),
    }
}

/// Commits the index as it is: no paths, no `-a`, no push, hooks left on.
pub(crate) fn commit(git: &Git, request: &CommitRequest) -> GitOutcome {
    let (mut transaction, isolated) = match IndexTransaction::begin(
        git, &request.root, &request.identity, Some(&request.expected_index),
    ) {
        Ok(transaction) => transaction,
        Err(error) => return GitOutcome::Failed { error },
    };
    let git = &isolated;
    let before = match prepare_commit(git, request) {
        Ok(before) => before,
        Err(error) => return GitOutcome::Failed { error },
    };
    // The message goes over stdin: it has no length limit there and cannot be
    // mistaken for an option.
    let message = request.message.clone();
    let mut feed = |stdin: &mut dyn Write| stdin.write_all(message.as_bytes());
    // Once Git starts, hooks or a ref update may have durable effects. Keep
    // the candidate index on ambiguous completion or failed publication;
    // deleting it would discard evidence needed for manual recovery.
    transaction.retain = true;
    let finished = match git.write(&args(&["commit", "--quiet", "-F", "-"]), Some(&mut feed)) {
        Ok(finished) => finished,
        Err(error) if error.code == ErrorCode::Unknown => return GitOutcome::Unknown,
        Err(error) => {
            transaction.retain = false;
            return GitOutcome::Failed { error };
        }
    };
    // A rejected hook can still have staged changes. Publish those too, as
    // normal Git would; failure to publish after a ref update is not a rollback.
    if transaction.publish().is_err() {
        return GitOutcome::Unknown;
    }
    // Hooks may have amended, signed or refused. What exists now is asked, not
    // assumed; and if it cannot be asked, the honest answer is "unknown" —
    // never a second attempt (G4).
    let Ok(after) = head(git) else {
        return GitOutcome::Unknown;
    };
    match (finished.ok(), after != before) {
        (true, true) => GitOutcome::Succeeded { commit: after },
        (false, false) => GitOutcome::Failed { error: finished.failure("git commit") },
        // Git says yes and HEAD did not move, or git says no and it did
        // (killed after the ref update, or somebody else committed meanwhile).
        _ => GitOutcome::Unknown,
    }
}

fn prepare_commit(git: &Git, request: &CommitRequest) -> Result<Option<String>, CallError> {
    let layout = target(&request.root, &request.identity)?;
    if request.message.trim().is_empty() {
        return Err(CallError::refused(RefusedReason::NothingToCommit));
    }
    let before = head(git)?;
    if before != request.expected_head {
        let spell = |head: &Option<String>| head.clone().unwrap_or_else(|| "unborn".into());
        return Err(CallError::mismatch(ErrorCode::Stale, spell(&request.expected_head), spell(&before)));
    }
    let index = layout::index_version(&layout.git_dir);
    if index != request.expected_index {
        return Err(CallError::mismatch(ErrorCode::Stale, &request.expected_index, index));
    }
    let staged = git.read(&args(&["diff", "--cached", "--quiet", "--exit-code"]))?;
    match staged.status.code() {
        Some(0) => Err(CallError::refused(RefusedReason::NothingToCommit)),
        Some(1) => Ok(before),
        _ => Err(staged.failure("git diff --cached")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::AtomicU64};

    #[test]
    fn a_listed_index_version_is_checked_after_locking() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let git = Git::new(&root, Arc::new(AtomicU64::new(0)));
        assert!(git.write(&args(&["init", "-q"]), None).unwrap().ok());
        let layout = layout::layout(&root).unwrap();
        let expected = layout::index_version(&layout.git_dir);
        std::fs::write(root.join("file"), b"external\n").unwrap();
        assert!(git.write(&args(&["add", "file"]), None).unwrap().ok());
        let external = std::fs::read(layout.git_dir.join("index")).unwrap();
        let request = StageRequest {
            operation_id: "stale-index".into(),
            root,
            identity: layout.identity,
            paths: vec![PathBuf::from("file")],
            expected: Expected::StatusRevision(1),
        };
        let error = match IndexTransaction::begin(&git, &request.root, &request.identity, Some(&expected)) {
            Ok(_) => panic!("accepted an index that changed since the list"),
            Err(error) => error,
        };
        assert_eq!(error.code, ErrorCode::Stale);
        assert_eq!(std::fs::read(layout.git_dir.join("index")).unwrap(), external);
        assert!(!layout.git_dir.join("index.lock").exists());
    }
}
