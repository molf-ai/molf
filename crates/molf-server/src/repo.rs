//! From a folder to its repository, without running `git` (S12, D290):
//! what the window files a session under when no project of the person's
//! holds it. Carried over from the archive (`molf-model/src/project.rs`):
//! every worktree of one repository shares its common `.git` directory, and
//! that directory's parent is the repository's own folder. Three small
//! files — `.git`, `commondir`, `HEAD` — so it can run on every change of
//! a session's folder instead of on a timer.

use std::{
    fs,
    path::{Path, PathBuf},
};

use molf_proto::{Repo, WirePath};

/// The `gitdir:` a linked worktree's `.git` file points to, absolute.
fn linked_dir(file: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(file).ok()?;
    let target = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?.trim();
    let target = Path::new(target);
    Some(if target.is_absolute() { target.to_path_buf() } else { file.parent()?.join(target) })
}

/// The shared directory of a linked worktree's own `.git` directory:
/// `commondir` names it, relative to it. `None` when there is none: the
/// `.git` file points at a whole repository's directory — a submodule's
/// (`.git/modules/<name>`) or one made with `--separate-git-dir` — and the
/// folder holding the file is that repository's own (D441). Its parent
/// would name `.git/modules` instead, a repository nobody has.
fn common_dir(dir: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(dir.join("commondir")).ok()?;
    let common = Path::new(text.trim());
    let common = if common.is_absolute() { common.to_path_buf() } else { dir.join(common) };
    // `../..` read as written: a path with `..` in it is not the same
    // text as the repository's folder found the other way.
    Some(common.canonicalize().unwrap_or(common))
}

/// The branch a checkout's own directory says it is on: `HEAD` naming
/// `refs/heads/<branch>`; nothing when it is detached.
fn branch(dir: &Path) -> Option<String> {
    let head = fs::read_to_string(dir.join("HEAD")).ok()?;
    head.trim().strip_prefix("ref: refs/heads/").map(str::to_string)
}

/// The repository `folder` is in, from `folder` up; `None` outside any.
pub fn resolve(folder: &Path) -> Option<Repo> {
    let mut current = Some(folder);
    while let Some(here) = current {
        let entry = here.join(".git");
        // A `.git` directory is a repository only if it has a HEAD — git
        // checks the same. A stray empty `.git` in `/tmp` (found on the
        // archive owner's machine) would otherwise swallow every
        // temporary folder.
        if entry.is_dir() && entry.join("HEAD").is_file() {
            let branch = branch(&entry);
            let here = WirePath::new(here);
            return Some(Repo { root: here.clone(), worktree: here, branch });
        }
        if entry.is_file()
            && let Some(dir) = linked_dir(&entry)
            && dir.join("HEAD").is_file()
        {
            let root = common_dir(&dir)
                .and_then(|common| common.parent().map(Path::to_path_buf))
                .unwrap_or_else(|| here.to_path_buf());
            let branch = branch(&dir);
            return Some(Repo { root: WirePath::new(root), worktree: WirePath::new(here), branch });
        }
        current = here.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository at `main` and a worktree of it at `linked`, laid out as
    /// `git worktree add` lays them out.
    fn repository(top: &Path) -> (PathBuf, PathBuf) {
        let main = top.join("app");
        let linked = top.join("app-fix");
        let own = main.join(".git/worktrees/app-fix");
        fs::create_dir_all(&own).unwrap();
        fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(own.join("HEAD"), "ref: refs/heads/fix\n").unwrap();
        fs::write(own.join("commondir"), "../..\n").unwrap();
        fs::create_dir_all(linked.join("src")).unwrap();
        fs::write(linked.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
        fs::create_dir_all(main.join("src/deep")).unwrap();
        (main.canonicalize().unwrap(), linked.canonicalize().unwrap())
    }

    #[test]
    fn a_folder_inside_the_main_checkout_is_its_repository() {
        let temp = tempfile::tempdir().unwrap();
        let (main, _) = repository(temp.path());
        let repo = resolve(&main.join("src/deep")).unwrap();
        assert_eq!((repo.root.as_path(), repo.worktree.as_path()), (main.as_path(), main.as_path()));
    }

    #[test]
    fn a_linked_worktree_names_the_repository_it_belongs_to() {
        let temp = tempfile::tempdir().unwrap();
        let (main, linked) = repository(temp.path());
        let repo = resolve(&linked.join("src")).unwrap();
        assert_eq!(repo.root.as_path(), main.as_path(), "the main checkout's folder");
        assert_eq!(repo.worktree.as_path(), linked.as_path());
        assert_eq!(repo.branch.as_deref(), Some("fix"), "the worktree's own branch");
        assert_eq!(resolve(&main).unwrap().branch.as_deref(), Some("main"));
    }

    /// D441: a submodule's `.git` file points at a whole repository's
    /// directory, with no `commondir`: the submodule's folder is its own
    /// repository — not `.git/modules` — and lies inside its parent's.
    #[test]
    fn a_submodule_is_a_repository_of_its_own() {
        let temp = tempfile::tempdir().unwrap();
        let (main, _) = repository(temp.path());
        let modules = main.join(".git/modules/lib");
        fs::create_dir_all(&modules).unwrap();
        fs::write(modules.join("HEAD"), "ref: refs/heads/trunk\n").unwrap();
        let lib = main.join("vendor/lib");
        fs::create_dir_all(lib.join("src")).unwrap();
        fs::write(lib.join(".git"), "gitdir: ../../.git/modules/lib\n").unwrap();
        let repo = resolve(&lib.join("src")).unwrap();
        assert_eq!((repo.root.as_path(), repo.worktree.as_path()), (lib.as_path(), lib.as_path()));
        assert_eq!(repo.branch.as_deref(), Some("trunk"));
    }

    #[test]
    fn outside_a_repository_and_beside_an_empty_dot_folder_there_is_none() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("plain/.git")).unwrap();
        assert_eq!(resolve(&temp.path().join("plain")), None, "a .git without HEAD is not one");
        assert_eq!(resolve(temp.path()), None);
    }
}
