//! The little of git a diff needs: which blob a path has in HEAD and in the
//! index, and the bytes of a blob.
//!
//! Always by argv, never through a shell, and a filesystem path is always a
//! literal pathspec (G4): `--` alone does not stop `*.rs` or `:(top)x` from
//! being read as a pattern. Blobs are fetched by object id and never by
//! `<rev>:<path>`, where a name that starts with `./` or carries a newline is
//! re-interpreted by the revision parser.

use std::{
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use molf_proto::{CallError, DiffSide};

use crate::paths::PlanBuilder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryKind {
    /// A file or a symlink: a blob either way, and git diffs a link as the
    /// text of its target.
    Blob,
    /// A submodule. There is a commit id and no content to show.
    Gitlink,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub oid: String,
    pub kind: EntryKind,
}

pub(crate) struct Git {
    root: PathBuf,
}

impl Git {
    pub fn new(root: &Path) -> Self {
        Self { root: root.to_path_buf() }
    }

    fn command(&self) -> Command {
        let mut command = Command::new("git");
        command
            // A reader must not rewrite the index to refresh its stat cache:
            // that write is an event on the very directory a diff observes,
            // and the loop it starts never ends (G3).
            .arg("--no-optional-locks")
            .arg("--literal-pathspecs")
            .arg("-C")
            .arg(&self.root)
            .stdin(Stdio::null());
        // A daemon started from inside a hook or an agent's shell can inherit
        // these, and they silently redirect every command to another
        // repository than the one `-C` names.
        for name in
            ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY", "GIT_PREFIX"]
        {
            command.env_remove(name);
        }
        command
    }

    /// The commit HEAD resolves to; `None` on an unborn branch.
    pub fn head_commit(&self) -> Result<Option<String>, CallError> {
        let output = run(self.command().args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]))?;
        if !output.status.success() {
            // `--quiet` turns "there is no such commit" into a bare exit code;
            // anything written to stderr is a real failure.
            return if output.stderr.is_empty() { Ok(None) } else { Err(failure("rev-parse", &output.stderr)) };
        }
        Ok(Some(String::from_utf8_lossy(&output.stdout).trim().to_string()))
    }

    pub fn tree_entry(&self, commit: &str, path: &Path) -> Result<Option<Entry>, CallError> {
        let output = run(self.command().args(["ls-tree", "-z", commit, "--"]).arg(path))?;
        if !output.status.success() {
            return Err(failure("ls-tree", &output.stderr));
        }
        // `<mode> SP <type> SP <oid> TAB <path> NUL`
        for record in output.stdout.split(|byte| *byte == 0) {
            let Some((meta, name)) = split_once(record, b'\t') else { continue };
            // A directory given as the path lists itself as a tree; a prefix
            // of other names lists nothing. Only the exact file counts.
            if name != path.as_os_str().as_bytes() {
                continue;
            }
            let mut fields = meta.split(|byte| *byte == b' ');
            let (_mode, kind, oid) = (fields.next(), fields.next(), fields.next());
            let kind = match kind {
                Some(b"blob") => EntryKind::Blob,
                Some(b"commit") => EntryKind::Gitlink,
                _ => continue,
            };
            if let Some(oid) = oid {
                return Ok(Some(Entry { oid: String::from_utf8_lossy(oid).into_owned(), kind }));
            }
        }
        Ok(None)
    }

    pub fn index_entry(&self, path: &Path) -> Result<Option<Entry>, CallError> {
        let output = run(self.command().args(["ls-files", "--stage", "-z", "--"]).arg(path))?;
        if !output.status.success() {
            return Err(failure("ls-files", &output.stderr));
        }
        // `<mode> SP <oid> SP <stage> TAB <path> NUL`. A conflicted path has
        // stages 1–3 and no stage 0; "ours" (2) is what the index side of a
        // plain diff stands for then.
        let mut found: Option<(u8, Entry)> = None;
        for record in output.stdout.split(|byte| *byte == 0) {
            let Some((meta, name)) = split_once(record, b'\t') else { continue };
            // A directory as the pathspec matches everything under it.
            if name != path.as_os_str().as_bytes() {
                continue;
            }
            let mut fields = meta.split(|byte| *byte == b' ');
            let (Some(mode), Some(oid), Some(stage)) = (fields.next(), fields.next(), fields.next()) else { continue };
            let stage = match stage {
                b"0" => 0,
                b"2" => 1,
                _ => 2,
            };
            if found.as_ref().is_none_or(|(best, _)| stage < *best) {
                let kind = if mode == b"160000" { EntryKind::Gitlink } else { EntryKind::Blob };
                found = Some((stage, Entry { oid: String::from_utf8_lossy(oid).into_owned(), kind }));
            }
        }
        Ok(found.map(|(_, entry)| entry))
    }

    pub fn blob(&self, oid: &str) -> Result<Vec<u8>, CallError> {
        let output = run(self.command().args(["cat-file", "blob", oid]))?;
        if !output.status.success() {
            return Err(failure("cat-file", &output.stderr));
        }
        Ok(output.stdout)
    }
}

fn run(command: &mut Command) -> Result<std::process::Output, CallError> {
    command.output().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => CallError::failed("git_not_found"),
        _ => CallError::failed(format!("git: {error}")),
    })
}

fn failure(what: &str, stderr: &[u8]) -> CallError {
    let text = String::from_utf8_lossy(stderr);
    CallError::failed(format!("git {what}: {}", text.lines().next().unwrap_or("").trim()))
}

fn split_once(bytes: &[u8], separator: u8) -> Option<(&[u8], &[u8])> {
    let at = bytes.iter().position(|byte| *byte == separator)?;
    Some((&bytes[..at], &bytes[at + 1..]))
}

/// Where this worktree keeps what a diff is read against. Resolved through
/// the gitfile and `commondir`, so a linked worktree watches its own `index`
/// and `HEAD` and the shared refs (G3).
#[derive(Debug, Clone)]
pub(crate) struct GitDirs {
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
}

impl GitDirs {
    pub fn resolve(root: &Path) -> Option<Self> {
        let git = molf_model::project::resolve(root).git?;
        Some(Self { git_dir: git.git_dir, common_dir: git.common_dir })
    }

    fn index(&self) -> PathBuf {
        self.git_dir.join("index")
    }

    fn head(&self) -> PathBuf {
        self.git_dir.join("HEAD")
    }

    fn packed_refs(&self) -> PathBuf {
        self.common_dir.join("packed-refs")
    }

    /// The loose file of the branch HEAD points at; `None` when detached.
    fn current_ref(&self) -> Option<PathBuf> {
        let head = fs::read(self.head()).ok()?;
        let name = head.strip_prefix(b"ref: ")?;
        let name = name.strip_suffix(b"\n").unwrap_or(name);
        Some(self.common_dir.join(OsStr::from_bytes(name)))
    }

    /// The files whose change can move a side of the diff. Staged reads
    /// HEAD ↔ index; Changes reads index ↔ working file and does not care
    /// where HEAD is.
    pub fn sources(&self, side: DiffSide) -> Vec<PathBuf> {
        let mut files = vec![self.index()];
        if side == DiffSide::Staged {
            files.push(self.head());
            files.extend(self.current_ref());
            files.push(self.packed_refs());
        }
        files
    }

    /// The directories holding those files, by name — not the files' inodes:
    /// git replaces `index` and refs through `*.lock` and a rename, exactly
    /// like an editor's atomic save. Never a recursive watch of the git dir.
    pub fn watch(&self, side: DiffSide, plan: &mut PlanBuilder) {
        for file in self.sources(side) {
            // A branch whose ref is packed has no loose file and often no
            // directory for one (`refs/heads/feature/`), hence `nearest`.
            plan.nearest(&file);
        }
    }
}
