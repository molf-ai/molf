//! `git worktree add` beside a repository, for `ctl worktree new`. Which
//! checkout a session is in is the daemon's to say (`SessionInfo::repo`,
//! S12); this only makes new ones.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// A worktree made by [`add`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
    /// The main checkout it sits beside.
    pub repo: PathBuf,
    /// The branch was made for it, rather than checked out.
    pub new_branch: bool,
}

/// Why no worktree was made.
#[derive(Debug)]
pub enum NoWorktree {
    /// Its folder is taken.
    Exists(PathBuf),
    /// Git said no, in its own words.
    Git(String),
}

/// The folder a worktree of `branch` gets: beside the main checkout, named
/// after it and the branch — `golove-frontend-feed-sound` — as the owner's
/// own worktrees are. A `/` in a branch would make a folder in a folder.
pub fn folder_for(repo: &Path, branch: &str) -> PathBuf {
    let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let branch: String = branch.chars().map(|c| if c == '/' || c == '\\' { '-' } else { c }).collect();
    repo.with_file_name(format!("{name}-{branch}"))
}

/// `git worktree add` for `branch` beside the repository `from` belongs to:
/// the branch checked out when it exists, made from `base` (or `HEAD`) when
/// it does not.
pub fn add(from: &Path, branch: &str, base: Option<&str>) -> Result<Worktree, NoWorktree> {
    let repo = main_checkout(from)?;
    let path = folder_for(&repo, branch);
    if path.exists() {
        return Err(NoWorktree::Exists(path));
    }
    let exists = git(&repo).args(["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]).status();
    let exists = exists.map_err(|error| NoWorktree::Git(error.to_string()))?.success();
    let mut add = git(&repo);
    add.args(["worktree", "add"]);
    if exists {
        add.arg(&path).arg(branch);
    } else {
        add.args(["-b", branch]).arg(&path);
        if let Some(base) = base {
            add.arg(base);
        }
    }
    run(&mut add)?;
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    Ok(Worktree { path, branch: branch.to_string(), repo, new_branch: !exists })
}

/// The main checkout of the repository `from` is in: the first entry of
/// `git worktree list`, whichever worktree `from` is.
fn main_checkout(from: &Path) -> Result<PathBuf, NoWorktree> {
    let listed = run(git(from).args(["worktree", "list", "--porcelain"]))?;
    listed
        .lines()
        .find_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
        .ok_or_else(|| NoWorktree::Git(format!("no worktree listed for {}", from.display())))
}

fn git(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir);
    command
}

/// Its output, or its error output as git said it.
fn run(command: &mut Command) -> Result<String, NoWorktree> {
    let output = command.output().map_err(|error| NoWorktree::Git(error.to_string()))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(NoWorktree::Git(String::from_utf8_lossy(&output.stderr).trim().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worktree_lies_beside_its_repository() {
        let repo = Path::new("/home/u/Git/golove-frontend");
        assert_eq!(folder_for(repo, "feed-sound"), Path::new("/home/u/Git/golove-frontend-feed-sound"));
        assert_eq!(folder_for(repo, "feat/x"), Path::new("/home/u/Git/golove-frontend-feat-x"));
    }
}
