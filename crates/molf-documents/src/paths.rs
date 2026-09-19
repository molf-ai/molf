//! The root boundary, and where to look for changes (V4, V12).
//!
//! Two questions about a path are answered here and nowhere else: may it be
//! opened under this root, and which directories have to be observed so that
//! whatever happens to it — a save through rename, a parent that disappears, a
//! link pointed elsewhere — is noticed.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

use molf_proto::{CallError, RefusedReason};
use molf_watch::Scope;

/// The kernel gives up on a chain of links at this length too, so a longer
/// one could not have been opened in the first place.
const MAX_LINK_HOPS: usize = 40;

/// The part of the boundary that needs no disk: a path is relative and never
/// climbs. `..` is refused rather than resolved, because resolving it as text
/// gives the wrong answer as soon as one component is a symlink, and nothing
/// the window sends needs it — names come from listings of the root.
pub(crate) fn clean_relative(path: &Path) -> Result<PathBuf, CallError> {
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => clean.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CallError::refused(RefusedReason::OutsideRoot));
            }
        }
    }
    Ok(clean)
}

pub(crate) fn check_root(root: &Path) -> Result<(), CallError> {
    if root.is_absolute() {
        Ok(())
    } else {
        // A relative root would be resolved against the daemon's cwd, which
        // means nothing to the window that sent it.
        Err(CallError::failed("root_not_absolute"))
    }
}

#[derive(Debug)]
pub(crate) enum Located {
    /// Exists, and its real location is inside the root.
    Found(PathBuf),
    Missing,
    /// A link on the way leads out of the root.
    Outside,
    Failed(io::Error),
}

/// The part that needs the disk, so it runs on a worker and again on every
/// re-read: a link can be pointed out of the root after the document was
/// opened.
pub(crate) fn locate(canonical_root: &Path, relative: &Path) -> Located {
    let full = canonical_root.join(relative);
    match fs::canonicalize(&full) {
        Ok(real) if real.starts_with(canonical_root) => Located::Found(real),
        Ok(_) => Located::Outside,
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
            // Absent is only `Missing` if the part that does exist is still
            // inside: `link-to-/etc/nothing` must not read as a file that is
            // merely not there yet.
            let mut ancestor = full.parent();
            while let Some(dir) = ancestor {
                if let Ok(real) = fs::canonicalize(dir) {
                    return if real.starts_with(canonical_root) { Located::Missing } else { Located::Outside };
                }
                ancestor = dir.parent();
            }
            Located::Missing
        }
        Err(error) => Located::Failed(error),
    }
}

/// One directory to observe, and which directory it was when the plan was
/// made. The identity is what makes a replaced parent visible: the path is the
/// same, the inode is not, and a watch placed on the old one sees nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WatchPoint {
    pub scope: Scope,
    identity: Option<(u64, u64)>,
}

pub(crate) type WatchPlan = Vec<WatchPoint>;

#[derive(Default)]
pub(crate) struct PlanBuilder {
    /// `None` is "any entry" and swallows names added to the same directory.
    dirs: BTreeMap<PathBuf, Option<BTreeSet<OsString>>>,
}

impl PlanBuilder {
    pub fn entry(&mut self, dir: &Path, name: &OsStr) {
        if let Some(names) = self.dirs.entry(dir.to_path_buf()).or_insert_with(|| Some(BTreeSet::new())) {
            names.insert(name.to_os_string());
        }
    }

    pub fn any_entry(&mut self, dir: &Path) {
        self.dirs.insert(dir.to_path_buf(), None);
    }

    /// Every directory from `base` down to the entry, each watched for the
    /// one name that leads further. Stops at the first directory that does
    /// not exist — which is exactly "re-subscribe through an existing
    /// ancestor" (V4): when `a/b/` is removed the plan ends at `a` looking
    /// for `b`, and when it comes back the next plan reaches the file again.
    /// The upper links of the chain are what notices a parent swapped by
    /// rename, which produces no event inside the parent itself.
    pub fn chain(&mut self, base: &Path, relative: &Path) {
        if !base.is_dir() {
            self.nearest(base);
            return;
        }
        let mut dir = base.to_path_buf();
        for component in relative.components() {
            if !dir.is_dir() {
                break;
            }
            self.entry(&dir, component.as_os_str());
            dir.push(component);
        }
    }

    /// The closest directory that exists above `path`, watched for the name
    /// that leads towards it. For git's files, where only presence matters.
    pub fn nearest(&mut self, path: &Path) {
        let mut child = path;
        while let Some(parent) = child.parent() {
            if parent.is_dir() {
                if let Some(name) = child.file_name() {
                    self.entry(parent, name);
                }
                return;
            }
            child = parent;
        }
    }

    /// A viewer that reads through a link follows changes of the link and of
    /// what it points at (V4). Hops that leave the root are not watched:
    /// observation never reaches further than opening does.
    pub fn link_hops(&mut self, canonical_root: &Path, start: &Path) {
        let mut current = start.to_path_buf();
        for _ in 0..MAX_LINK_HOPS {
            let is_link = fs::symlink_metadata(&current).map(|meta| meta.file_type().is_symlink()).unwrap_or(false);
            if !is_link {
                return;
            }
            let (Ok(target), Some(base)) = (fs::read_link(&current), current.parent()) else { return };
            let next = base.join(target);
            let (Some(parent), Some(name)) = (next.parent(), next.file_name()) else { return };
            match fs::canonicalize(parent) {
                Ok(real) if real.starts_with(canonical_root) => {
                    self.entry(&real, name);
                    current = real.join(name);
                }
                _ => return,
            }
        }
    }

    pub fn finish(self) -> WatchPlan {
        self.dirs
            .into_iter()
            .map(|(path, names)| {
                let identity = fs::metadata(&path).ok().map(|meta| (meta.dev(), meta.ino()));
                let names = names.map(|names| names.into_iter().collect());
                WatchPoint { scope: Scope::Dir { path, names }, identity }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_that_climbs_or_is_absolute_is_refused_before_touching_the_disk() {
        assert_eq!(clean_relative(Path::new("./a/./b")).unwrap(), PathBuf::from("a/b"));
        assert_eq!(clean_relative(Path::new("")).unwrap(), PathBuf::new());
        for path in ["../x", "a/../../x", "a/../b", "/etc/passwd"] {
            let error = clean_relative(Path::new(path)).unwrap_err();
            assert_eq!(error.reason(), Some(RefusedReason::OutsideRoot), "{path}");
        }
    }

    #[test]
    fn the_chain_ends_at_the_deepest_directory_that_exists() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        fs::create_dir_all(root.join("a")).unwrap();
        let mut plan = PlanBuilder::default();
        plan.chain(&root, Path::new("a/b/file.txt"));
        let scopes: Vec<Scope> = plan.finish().into_iter().map(|point| point.scope).collect();
        assert_eq!(
            scopes,
            vec![
                Scope::Dir { path: root.clone(), names: Some(vec!["a".into()]) },
                Scope::Dir { path: root.join("a"), names: Some(vec!["b".into()]) },
            ]
        );
    }

    #[test]
    fn a_replaced_directory_is_a_different_plan() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        fs::create_dir_all(root.join("dir")).unwrap();
        let plan = |root: &Path| {
            let mut plan = PlanBuilder::default();
            plan.chain(root, Path::new("dir/f"));
            plan.finish()
        };
        let before = plan(&root);
        // Created before the old one is removed, so the inode cannot be reused.
        fs::create_dir_all(root.join("new")).unwrap();
        fs::rename(root.join("dir"), root.join("old")).unwrap();
        fs::rename(root.join("new"), root.join("dir")).unwrap();
        assert_ne!(before, plan(&root));
    }
}
