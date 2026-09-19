//! Where a worktree keeps its git data, and which worktree it is — read from
//! files, without a git process (G2, G10).

use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Seek, SeekFrom},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use molf_model::project;
use molf_proto::{CallError, ErrorCode, GitRootInfo, GitRootState, WirePath};

use molf_watch::Scope;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Layout {
    pub root: PathBuf,
    /// Holds this worktree's `index` and `HEAD`.
    pub git_dir: PathBuf,
    /// Holds what the worktrees of one repository share: refs, `packed-refs`,
    /// `config`, `info/exclude`. The same as `git_dir` for the main worktree.
    pub common_dir: PathBuf,
    pub identity: String,
    pub branch: Option<String>,
    /// `refs/heads/<branch>` when HEAD is symbolic.
    head_ref: Option<OsString>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Problem {
    Missing,
    Inaccessible,
    NotRepository,
}

impl Problem {
    pub fn state(self) -> GitRootState {
        match self {
            Problem::Missing => GitRootState::Missing,
            Problem::Inaccessible => GitRootState::Inaccessible,
            Problem::NotRepository => GitRootState::NotRepository,
        }
    }

    pub fn error(self) -> CallError {
        match self {
            Problem::Missing => CallError::new(ErrorCode::Missing).with_message("the worktree folder is missing"),
            Problem::Inaccessible => CallError::failed("the worktree folder cannot be read"),
            Problem::NotRepository => CallError::new(ErrorCode::Missing).with_message("not the root of a git worktree"),
        }
    }
}

pub(crate) fn layout(root: &Path) -> Result<Layout, Problem> {
    let classify = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => Problem::Missing,
        _ => Problem::Inaccessible,
    };
    if !std::fs::metadata(root).map_err(classify)?.is_dir() {
        return Err(Problem::NotRepository);
    }
    // `resolve` reads "cannot look" as "not here" and climbs to the parent; a
    // folder we may not list would come out as part of whatever repository
    // surrounds it.
    std::fs::read_dir(root).map_err(classify)?;

    // The root itself, not the nearest one above it: a pin on a subfolder of a
    // repository is not a worktree, and status there would be the status of
    // something the person did not choose (G10).
    let git = project::resolve(root).git.filter(|git| git.worktree_root == root).ok_or(Problem::NotRepository)?;
    let identity = identity(&git.git_dir).ok_or(Problem::NotRepository)?;
    let head_ref = std::fs::read(git.git_dir.join("HEAD")).ok().and_then(|head| {
        let target = head.strip_prefix(b"ref: ")?;
        Some(OsStr::from_bytes(target.trim_ascii()).to_os_string())
    });
    Ok(Layout {
        root: root.to_path_buf(),
        git_dir: git.git_dir,
        common_dir: git.common_dir,
        identity,
        branch: git.branch,
        head_ref,
    })
}

/// Names *this* worktree of *this* repository: a folder that was deleted and
/// cloned again is a different one, and an action aimed at the old one must
/// not land in the new (G2).
///
/// It is the git dir's device, inode and birth time. The path alone is the
/// thing that stays the same across a replacement. The inode alone is reused
/// by ext4 within seconds. Modification and change times move with every
/// `index.lock`. Birth time is set once; where the filesystem does not record
/// it the field is zero and the identity is as strong as the inode. A linked
/// worktree's git dir is `<common>/worktrees/<name>`, created by `git worktree
/// add`, so removing and re-adding a worktree changes it too.
fn identity(git_dir: &Path) -> Option<String> {
    let meta = std::fs::metadata(git_dir).ok()?;
    let born =
        meta.created().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map_or(0, |since| since.as_nanos());
    Some(format!("{:x}-{:x}-{:x}", meta.dev(), meta.ino(), born))
}

/// A version of the index that is cheap enough to read on every status: the
/// checksum git keeps in the file's last bytes, which changes with any write
/// of the index. Read *before* the status it is published with — if the index
/// moves during the run the published version is the older one, and a Commit
/// pressed against it is refused as stale instead of committing entries the
/// person never saw (G4).
///
/// With `index.skipHash` the checksum is all zeros; size, mtime and inode
/// stand in for it then.
pub(crate) fn index_version(git_dir: &Path) -> String {
    const CHECKSUM_BYTES: u64 = 20;
    let path = git_dir.join("index");
    let read = || -> io::Result<String> {
        let mut file = std::fs::File::open(&path)?;
        let meta = file.metadata()?;
        let mut tail = Vec::new();
        file.seek(SeekFrom::Start(meta.len().saturating_sub(CHECKSUM_BYTES)))?;
        file.read_to_end(&mut tail)?;
        if tail.iter().all(|byte| *byte == 0) {
            return Ok(format!("stat:{:x}-{:x}.{:x}-{:x}", meta.len(), meta.mtime(), meta.mtime_nsec(), meta.ino()));
        }
        Ok(tail.iter().map(|byte| format!("{byte:02x}")).collect())
    };
    match read() {
        Ok(version) => version,
        Err(error) if error.kind() == io::ErrorKind::NotFound => "absent".to_string(),
        Err(error) => format!("unreadable:{:?}", error.kind()),
    }
}

/// An operation git is in the middle of. There is no merge editor, so while
/// one of these is under way Stage, Unstage and Commit are refused rather than
/// allowed to conclude somebody's merge by accident (G4).
pub(crate) fn in_progress(git_dir: &Path) -> Option<String> {
    let has = |name: &str| git_dir.join(name).exists();
    if has("rebase-merge") || has("rebase-apply") {
        Some("rebase".into())
    } else if has("MERGE_HEAD") {
        Some("merge".into())
    } else if has("CHERRY_PICK_HEAD") {
        Some("cherry_pick".into())
    } else if has("REVERT_HEAD") {
        Some("revert".into())
    } else {
        None
    }
}

impl Layout {
    /// What is watched for a status (G3): the worktree, and the handful of git
    /// files whose change alters what status reports. Directories, because
    /// git replaces these files by rename and a watch on the old inode would
    /// be looking at nothing; never `objects` or `logs`.
    ///
    /// The names are a list on purpose. Everything git writes while working —
    /// `index.lock`, `COMMIT_EDITMSG`, `FETCH_HEAD`, `gc.pid` — lands in the
    /// same directory, and none of it changes the answer. A lock that matters
    /// ends as a rename onto `index` or `HEAD`, which is in the list.
    pub fn scopes(&self) -> Vec<Scope> {
        let names = |names: &[&str]| Some(names.iter().map(OsString::from).collect());
        let mut scopes = vec![
            Scope::Tree { root: self.root.clone() },
            Scope::Dir {
                path: self.git_dir.clone(),
                names: names(&[
                    "index",
                    "HEAD",
                    "MERGE_HEAD",
                    "CHERRY_PICK_HEAD",
                    "REVERT_HEAD",
                    "rebase-merge",
                    "rebase-apply",
                    "config.worktree",
                    // The main worktree keeps the shared files right here.
                    "packed-refs",
                    "config",
                ]),
            },
            Scope::Dir { path: self.common_dir.join("info"), names: names(&["exclude"]) },
        ];
        if self.common_dir != self.git_dir {
            scopes.push(Scope::Dir { path: self.common_dir.clone(), names: names(&["packed-refs", "config"]) });
        }
        // The branch HEAD points at: a commit, a reset or an `update-ref` from
        // anywhere moves this file and may touch nothing else. The folder may
        // not exist yet (an unborn branch, a ref that is only packed); the
        // watcher waits for it at the nearest ancestor that does.
        if let Some(head_ref) = &self.head_ref {
            let file = self.common_dir.join(head_ref);
            if let (Some(folder), Some(name)) = (file.parent(), file.file_name()) {
                scopes.push(Scope::Dir { path: folder.to_path_buf(), names: Some(vec![name.to_os_string()]) });
            }
        }
        // Reftable keeps every ref in one folder of its own.
        let reftable = self.common_dir.join("reftable");
        if reftable.is_dir() {
            scopes.push(Scope::Dir { path: reftable, names: None });
        }
        scopes
    }
}

/// PR18/G10: the worktree nearest to `source`, then the pins, each checked.
/// Nothing is searched: three small files per candidate, no git process, no
/// look inside any folder for repositories.
pub(crate) fn context(source: Option<&Path>, pins: &[PathBuf]) -> Vec<GitRootInfo> {
    let automatic = source.and_then(|source| project::resolve(source).git).map(|git| git.worktree_root);
    let mut roots = Vec::new();
    // First, unless it is one of the pins: then it stays where the person put
    // it and only gains the mark (G7).
    if let Some(root) = &automatic
        && !pins.iter().any(|pin| pin == root)
    {
        roots.push(describe(root, true, false));
    }
    for (position, pin) in pins.iter().enumerate() {
        if pins[..position].contains(pin) {
            continue;
        }
        roots.push(describe(pin, automatic.as_ref() == Some(pin), true));
    }
    roots
}

fn describe(root: &Path, automatic: bool, pinned: bool) -> GitRootInfo {
    let (state, identity, branch) = match layout(root) {
        Ok(layout) => (GitRootState::Ready, layout.identity, layout.branch),
        Err(problem) => (problem.state(), String::new(), None),
    };
    GitRootInfo { root: WirePath::from(root), identity, branch, state, automatic, pinned }
}
