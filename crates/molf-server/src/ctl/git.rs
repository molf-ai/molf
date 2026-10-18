//! Git, as far as `ctl` needs it: which checkout a session's folder is in and
//! on which branch — read from the files under `.git`, so that listing ten
//! sessions starts no process — and `git worktree add` beside a repository.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// The checkout a folder is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    /// The checkout's top folder: the repository's own, or a linked
    /// worktree's.
    pub root: PathBuf,
    /// `None` on a detached head.
    pub branch: Option<String>,
    /// The main checkout, which every linked worktree of the repository
    /// shares: what tells two worktrees of one project apart from two
    /// projects.
    pub repo: PathBuf,
}

/// The checkout `folder` is in, if any. Only what the files say: a
/// repository git would refuse for another reason still reads as one.
pub fn checkout(folder: &Path) -> Option<Checkout> {
    for dir in folder.ancestors() {
        let dot = dir.join(".git");
        let git_dir = if dot.is_dir() {
            dot
        } else if dot.is_file() {
            // A linked worktree, or a submodule: `gitdir: <path>`.
            let text = std::fs::read_to_string(&dot).ok()?;
            let target = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?.trim();
            dir.join(target)
        } else {
            continue;
        };
        let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
        let branch = head.trim().strip_prefix("ref: refs/heads/").map(str::to_string);
        let common = match std::fs::read_to_string(git_dir.join("commondir")) {
            Ok(text) => git_dir.join(text.trim()),
            Err(_) => git_dir.clone(),
        };
        let common = std::fs::canonicalize(&common).unwrap_or(common);
        // A repository's `.git` lies in its main checkout; a bare one is
        // its own.
        let repo = match common.file_name() {
            Some(name) if name == ".git" => common.parent().map_or(common.clone(), Path::to_path_buf),
            _ => common,
        };
        return Some(Checkout { root: dir.to_path_buf(), branch, repo });
    }
    None
}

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

    /// A repository, its linked worktree and a folder in each, as git
    /// lays them out — written by hand, so the test needs no git.
    #[test]
    fn a_checkout_is_read_from_its_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let repo = root.join("shop");
        let git = repo.join(".git");
        std::fs::create_dir_all(git.join("worktrees/shop-feat")).unwrap();
        std::fs::create_dir_all(repo.join("src/deep")).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let linked = root.join("shop-feat");
        std::fs::create_dir_all(linked.join("lib")).unwrap();
        std::fs::write(linked.join(".git"), format!("gitdir: {}\n", git.join("worktrees/shop-feat").display()))
            .unwrap();
        std::fs::write(git.join("worktrees/shop-feat/HEAD"), "ref: refs/heads/feat/sound\n").unwrap();
        std::fs::write(git.join("worktrees/shop-feat/commondir"), "../..\n").unwrap();

        assert_eq!(
            checkout(&repo.join("src/deep")),
            Some(Checkout { root: repo.clone(), branch: Some("main".into()), repo: repo.clone() })
        );
        assert_eq!(
            checkout(&linked.join("lib")),
            Some(Checkout { root: linked.clone(), branch: Some("feat/sound".into()), repo: repo.clone() })
        );
        std::fs::write(git.join("HEAD"), "3f2a9c0d1e\n").unwrap();
        assert_eq!(checkout(&repo).unwrap().branch, None, "detached");
        assert_eq!(checkout(&root), None);
    }

    #[test]
    fn a_worktree_lies_beside_its_repository() {
        let repo = Path::new("/home/u/Git/golove-frontend");
        assert_eq!(folder_for(repo, "feed-sound"), Path::new("/home/u/Git/golove-frontend-feed-sound"));
        assert_eq!(folder_for(repo, "feat/x"), Path::new("/home/u/Git/golove-frontend-feat-x"));
    }
}
