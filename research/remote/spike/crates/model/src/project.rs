//! From a working directory to a project, without running `git`.
//!
//! A project is the repository, not the folder: every worktree of one
//! repository shares its common `.git` directory, and that directory's parent
//! is the project root. A folder outside any repository is a project of its
//! own. All of this is three small files (`.git`, `commondir`, `HEAD`), which
//! is why it can run on every cwd change instead of on a timer.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitInfo {
    /// The directory holding the `.git` entry the cwd resolved to.
    pub worktree_root: PathBuf,
    /// This worktree's git dir (`.git` or `.git/worktrees/<name>`).
    pub git_dir: PathBuf,
    /// The repository's shared git dir; identical to `git_dir` for the main
    /// worktree.
    pub common_dir: PathBuf,
    pub branch: Option<String>,
    pub linked_worktree: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The project's identity and display root.
    pub root: PathBuf,
    pub git: Option<GitInfo>,
}

impl Resolved {
    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.root.to_string_lossy().into_owned())
    }
}

pub fn resolve(cwd: &Path) -> Resolved {
    let mut dir = Some(cwd);
    while let Some(current) = dir {
        let entry = current.join(".git");
        // A directory called `.git` is a repository only if it has a HEAD —
        // git checks the same. A stray empty `.git` in `/tmp` (found on the
        // owner's machine) would otherwise swallow every temporary folder.
        if entry.is_dir() && entry.join("HEAD").is_file() {
            return Resolved {
                root: current.to_path_buf(),
                git: Some(GitInfo {
                    worktree_root: current.to_path_buf(),
                    branch: read_branch(&entry),
                    common_dir: entry.clone(),
                    git_dir: entry,
                    linked_worktree: false,
                }),
            };
        }
        if entry.is_file()
            && let Some(git_dir) = read_gitdir_file(&entry)
            && git_dir.join("HEAD").is_file()
        {
            let common_dir = read_common_dir(&git_dir);
            let root = common_dir.parent().map(Path::to_path_buf).unwrap_or_else(|| current.to_path_buf());
            return Resolved {
                root,
                git: Some(GitInfo {
                    worktree_root: current.to_path_buf(),
                    branch: read_branch(&git_dir),
                    linked_worktree: git_dir != common_dir,
                    git_dir,
                    common_dir,
                }),
            };
        }
        dir = current.parent();
    }
    Resolved { root: cwd.to_path_buf(), git: None }
}

/// `.git` as a file: `gitdir: <path>`, relative to the file's directory.
fn read_gitdir_file(entry: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(entry).ok()?;
    let target = text.strip_prefix("gitdir:")?.trim();
    let base = entry.parent()?;
    Some(normalize(&base.join(target)))
}

/// `<git_dir>/commondir` names the shared dir for a linked worktree.
fn read_common_dir(git_dir: &Path) -> PathBuf {
    match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(text) => normalize(&git_dir.join(text.trim())),
        Err(_) => git_dir.to_path_buf(),
    }
}

fn read_branch(git_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: ") {
        Some(reference) => Some(reference.strip_prefix("refs/heads/").unwrap_or(reference).to_string()),
        None => Some(head.chars().take(7).collect()),
    }
}

/// Every worktree the repository knows, main one first — read from the common
/// dir's `worktrees/*/gitdir` files, which each point at `<worktree>/.git`.
pub fn worktrees(common_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(main) = common_dir.parent() {
        out.push(main.to_path_buf());
    }
    if let Ok(entries) = std::fs::read_dir(common_dir.join("worktrees")) {
        for entry in entries.flatten() {
            if let Ok(text) = std::fs::read_to_string(entry.path().join("gitdir"))
                && let Some(root) = Path::new(text.trim()).parent()
            {
                out.push(root.to_path_buf());
            }
        }
    }
    out
}

/// `a/b/../c` → `a/c` without touching the filesystem (the paths in git's
/// files are often relative and often contain `..`).
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn a_worktree_in_another_folder_belongs_to_the_same_project() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(repo.join("pkg/a")).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "x"]);
        let wt = temp.path().join("repo-feature");
        git(&repo, &["worktree", "add", "-q", "-b", "feature", wt.to_str().unwrap()]);

        let main = resolve(&repo.join("pkg/a"));
        assert_eq!(main.root, repo);
        let git_info = main.git.unwrap();
        assert_eq!(git_info.branch.as_deref(), Some("main"));
        assert!(!git_info.linked_worktree);

        let linked = resolve(&wt);
        assert_eq!(linked.root, repo, "the worktree resolves to the main root");
        let git_info = linked.git.unwrap();
        assert_eq!(git_info.branch.as_deref(), Some("feature"));
        assert!(git_info.linked_worktree);
        assert_eq!(git_info.worktree_root, wt);

        let mut all = worktrees(&git_info.common_dir);
        all.sort();
        let mut expected = vec![repo.clone(), wt.clone()];
        expected.sort();
        assert_eq!(all, expected);
    }

    #[test]
    fn a_plain_folder_is_its_own_project() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("notes");
        std::fs::create_dir_all(&folder).unwrap();
        let resolved = resolve(&folder);
        assert_eq!(resolved.root, folder);
        assert!(resolved.git.is_none());
        assert_eq!(resolved.name(), "notes");
    }
}
