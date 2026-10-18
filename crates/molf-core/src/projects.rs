//! The list as folders (S12, D290): which project a session is filed
//! under, and under it which worktree. Not an automaton: a function of the
//! list, the person's projects and where each session's terminal is.
//!
//! A session goes, in this order of preference, under:
//!
//! 1. the person's project whose folder or worktree holds its folder — the
//!    deepest one; or whose folder is the session's repository, for a
//!    worktree of it that lives elsewhere;
//! 2. else its repository, as a project of its own (automatic);
//! 3. else "Other", one per host.
//!
//! Membership is decided anew on every draw: `cd` moves a session and
//! nothing is stored about it. The archive kept a manual "home" per session
//! in the daemon (P29, D57): a second truth beside the folder, for a list
//! that only groups.

use std::path::{Path, PathBuf};

/// One of the person's projects as the grouping sees it: its host and its
/// folders, the main one first. A folder ending in `*` holds every path
/// that starts with the rest — worktrees made after the project was added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders<H> {
    pub host: H,
    pub folders: Vec<String>,
}

/// How deep `folder` holds `cwd` — the length of what matched — and which
/// folder that is: itself, or for a pattern the folder of the path it took.
fn holds(folder: &str, cwd: &Path) -> Option<(usize, PathBuf)> {
    if let Some(prefix) = folder.strip_suffix('*') {
        // Text, not components: `app-*` is written to take `app-fix`.
        let text = cwd.to_str()?;
        let rest = text.strip_prefix(prefix).filter(|_| prefix.starts_with('/'))?;
        let name = rest.split('/').next().unwrap_or(rest);
        return Some((prefix.len(), PathBuf::from(format!("{prefix}{name}"))));
    }
    if folder.is_empty() {
        return None;
    }
    let trimmed = folder.trim_end_matches('/');
    let folder = Path::new(if trimmed.is_empty() { "/" } else { trimmed });
    // Components, not text: `/src/app` does not hold `/src/app-fix`, which
    // is the sibling worktree a project names on purpose when it wants it.
    (folder.has_root() && cwd.starts_with(folder)).then(|| (trimmed.len(), folder.to_path_buf()))
}

/// The person's project of `host` holding `cwd` — the deepest, and of two
/// as deep the first — with the worktree it is in when that is not the
/// project's own folder.
pub fn project_of<H: PartialEq>(projects: &[Folders<H>], host: &H, cwd: &Path) -> Option<(usize, Option<PathBuf>)> {
    let mut best: Option<(usize, usize, Option<PathBuf>)> = None;
    for (index, project) in projects.iter().enumerate().filter(|(_, project)| project.host == *host) {
        for (n, folder) in project.folders.iter().enumerate() {
            let Some((depth, held)) = holds(folder, cwd) else { continue };
            if best.as_ref().is_none_or(|(_, deepest, _)| depth > *deepest) {
                best = Some((index, depth, (n > 0).then_some(held)));
            }
        }
    }
    best.map(|(index, _, worktree)| (index, worktree))
}

/// What a folder of the list is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Kind<H> {
    /// A project of the person's, by its index in the list given.
    Project(usize),
    /// A repository no project of the person's holds: a project of its own,
    /// by its host and its folder, named after the folder.
    Repo(H, PathBuf),
    /// What is in no project and no repository, of one host.
    Other(H),
}

/// A row as filed: its place in the person's order, its key, and the
/// worktree it is in when that is not its project's own folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filed<K> {
    pub index: usize,
    pub key: K,
    pub worktree: Option<PathBuf>,
}

/// A folder of the list and its rows: those in the project's own folder
/// first, then each worktree's together, each part in the person's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group<K, H> {
    pub kind: Kind<H>,
    pub rows: Vec<Filed<K>>,
}

/// One row of the list, as much of it as the grouping reads: the
/// repository is the daemon's (`SessionInfo::repo`) — its own folder and
/// the checkout the session is in.
#[derive(Debug, Clone, Copy)]
pub struct Row<'a, K, H> {
    pub key: K,
    pub host: H,
    pub cwd: &'a Path,
    pub repo: Option<(&'a Path, &'a Path)>,
}

/// The worktree a row is in, from its repository, when that is not
/// `own` — the folder its project is named by.
fn linked(repo: Option<(&Path, &Path)>, own: &Path) -> Option<PathBuf> {
    let (root, worktree) = repo?;
    (worktree != root && worktree != own).then(|| worktree.to_path_buf())
}

/// The list as folders (S12): the person's projects in their order, empty
/// ones too, so that their "+" is there; then the repositories no project
/// holds, by name; then "Other" of each host that has rows in it.
pub fn groups<'a, K: Copy, H: PartialEq + Ord + Clone + 'a>(
    rows: impl IntoIterator<Item = Row<'a, K, H>>,
    projects: &[Folders<H>],
) -> Vec<Group<K, H>> {
    let mut filed: Vec<Group<K, H>> =
        (0..projects.len()).map(|index| Group { kind: Kind::Project(index), rows: Vec::new() }).collect();
    let mut repos: Vec<Group<K, H>> = Vec::new();
    let mut others: Vec<Group<K, H>> = Vec::new();
    // A project's own folder, to know a worktree of it elsewhere by its
    // repository.
    let own = |index: usize| projects[index].folders.first().map(|f| PathBuf::from(f.trim_end_matches('/')));
    for (index, row) in rows.into_iter().enumerate() {
        let by_folder = project_of(projects, &row.host, row.cwd);
        let by_repo = || {
            let (root, _) = row.repo?;
            (0..projects.len()).find(|i| projects[*i].host == row.host && own(*i).as_deref() == Some(root))
        };
        if let Some((project, worktree)) = by_folder {
            let worktree = worktree.or_else(|| linked(row.repo, &own(project).unwrap_or_default()));
            filed[project].rows.push(Filed { index, key: row.key, worktree });
        } else if let Some(project) = by_repo() {
            let worktree = linked(row.repo, &own(project).unwrap_or_default());
            filed[project].rows.push(Filed { index, key: row.key, worktree });
        } else if let Some((root, _)) = row.repo {
            let kind = Kind::Repo(row.host.clone(), root.to_path_buf());
            let filed_row = Filed { index, key: row.key, worktree: linked(row.repo, root) };
            match repos.iter_mut().find(|group| group.kind == kind) {
                Some(group) => group.rows.push(filed_row),
                None => repos.push(Group { kind, rows: vec![filed_row] }),
            }
        } else {
            let kind = Kind::Other(row.host.clone());
            let filed_row = Filed { index, key: row.key, worktree: None };
            match others.iter_mut().find(|group| group.kind == kind) {
                Some(group) => group.rows.push(filed_row),
                None => others.push(Group { kind, rows: vec![filed_row] }),
            }
        }
    }
    let name = |kind: &Kind<H>| match kind {
        Kind::Repo(host, root) => {
            (root.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default(), host.clone())
        }
        _ => unreachable!("only repositories are sorted by name"),
    };
    repos.sort_by_cached_key(|group| name(&group.kind));
    others.sort_by(|a, b| match (&a.kind, &b.kind) {
        (Kind::Other(a), Kind::Other(b)) => a.cmp(b),
        _ => std::cmp::Ordering::Equal,
    });
    let mut all: Vec<Group<K, H>> = filed.into_iter().chain(repos).chain(others).collect();
    // The project's own folder first, then each worktree's rows together;
    // stable, so each part keeps the person's order.
    for group in &mut all {
        group.rows.sort_by(|a, b| a.worktree.cmp(&b.worktree));
    }
    all
}

/// What a worktree is called under its project: its folder's name without
/// the project's, as `golove-frontend-feed-sound` is `feed-sound` under
/// `golove-frontend`; another name whole.
pub fn worktree_name(worktree: &Path, own: &Path) -> String {
    let name = worktree.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let own = own.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match name.strip_prefix(&own).and_then(|rest| rest.strip_prefix(['-', '_', '.'])) {
        Some(rest) if !own.is_empty() && !rest.is_empty() => rest.to_string(),
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(host: u16, folders: &[&str]) -> Folders<u16> {
        Folders { host, folders: folders.iter().map(|f| f.to_string()).collect() }
    }

    fn of(projects: &[Folders<u16>], host: u16, cwd: &str) -> Option<usize> {
        project_of(projects, &host, Path::new(cwd)).map(|(index, _)| index)
    }

    #[test]
    fn a_folder_holds_what_is_inside_it_and_not_its_siblings() {
        let projects = [project(0, &["/home/me/Git/seoffy"])];
        assert_eq!(of(&projects, 0, "/home/me/Git/seoffy"), Some(0));
        assert_eq!(of(&projects, 0, "/home/me/Git/seoffy/src/lib"), Some(0));
        assert_eq!(of(&projects, 0, "/home/me/Git/seoffy-templates"), None, "a sibling with a longer name");
        assert_eq!(of(&projects, 0, "/home/me/Git"), None);
        let trailing = [project(0, &["/home/me/Git/seoffy/"])];
        assert_eq!(of(&trailing, 0, "/home/me/Git/seoffy/x"), Some(0), "a slash at the end changes nothing");
    }

    #[test]
    fn the_deepest_project_wins_and_a_tie_goes_to_the_first() {
        let projects =
            [project(0, &["/home/me"]), project(0, &["/home/me/Git/app"]), project(0, &["/home/me/Git/app"])];
        assert_eq!(of(&projects, 0, "/home/me/Git/app/src"), Some(1));
        assert_eq!(of(&projects, 0, "/home/me/notes"), Some(0));
        assert_eq!(of(&projects, 0, "/etc"), None);
    }

    #[test]
    fn worktrees_beside_the_project_are_filed_under_it() {
        let projects = [
            project(0, &["/g/golove-frontend", "/g/golove-frontend-feed-sound", "/g/golove-frontend-buildcheck"]),
            project(0, &["/g/seoffy", "/g/seoffy-*"]),
            project(0, &["/g/seoffy-templates"]),
        ];
        let found = project_of(&projects, &0, Path::new("/g/golove-frontend-feed-sound/src"));
        assert_eq!(found, Some((0, Some(PathBuf::from("/g/golove-frontend-feed-sound")))));
        assert_eq!(of(&projects, 0, "/g/golove-frontend-other"), None, "only the folders named");
        let pattern = project_of(&projects, &0, Path::new("/g/seoffy-new-branch/src"));
        assert_eq!(pattern, Some((1, Some(PathBuf::from("/g/seoffy-new-branch")))), "a pattern takes later ones");
        assert_eq!(of(&projects, 0, "/g/seoffy-templates/x"), Some(2), "a project of its own is deeper than a pattern");
        assert_eq!(project_of(&projects, &0, Path::new("/g/seoffy")), Some((1, None)), "the project's own folder");
    }

    #[test]
    fn a_project_holds_only_its_own_hosts_sessions() {
        let projects = [project(1, &["/home/me/app"])];
        assert_eq!(of(&projects, 1, "/home/me/app"), Some(0));
        assert_eq!(of(&projects, 0, "/home/me/app"), None, "the same path on another machine");
    }

    #[test]
    fn a_relative_or_empty_folder_holds_nothing() {
        let projects = [project(0, &["app", "", "*"])];
        assert_eq!(of(&projects, 0, "/app"), None);
        assert_eq!(of(&projects, 0, "app"), None);
    }

    /// The rows of each group, by key, with their worktree's folder name.
    type Shape = Vec<(Kind<u16>, Vec<(u64, Option<String>)>)>;

    fn shape(groups: &[Group<u64, u16>]) -> Shape {
        groups
            .iter()
            .map(|g| {
                let rows = g
                    .rows
                    .iter()
                    .map(|r| (r.key, r.worktree.as_ref().map(|w| w.file_name().unwrap().to_string_lossy().into())))
                    .collect();
                (g.kind.clone(), rows)
            })
            .collect()
    }

    #[test]
    fn the_list_is_projects_then_repositories_then_other_per_host() {
        let projects = [project(0, &["/g/app"]), project(0, &["/g/empty"])];
        let p = |s: &'static str| Path::new(s);
        let rows = [
            Row { key: 1, host: 0u16, cwd: p("/g/app/src"), repo: Some((p("/g/app"), p("/g/app"))) },
            Row { key: 2, host: 0, cwd: p("/tmp"), repo: None },
            // A worktree of `app` elsewhere: the daemon says whose it is.
            Row { key: 3, host: 0, cwd: p("/g/app-fix"), repo: Some((p("/g/app"), p("/g/app-fix"))) },
            Row { key: 4, host: 0, cwd: p("/g/zeta/x"), repo: Some((p("/g/zeta"), p("/g/zeta"))) },
            Row { key: 5, host: 1, cwd: p("/srv"), repo: None },
            Row { key: 6, host: 0, cwd: p("/g/app"), repo: Some((p("/g/app"), p("/g/app"))) },
            Row { key: 7, host: 0, cwd: p("/g/Alpha"), repo: Some((p("/g/Alpha"), p("/g/Alpha"))) },
        ];
        let groups = groups(rows, &projects);
        assert_eq!(
            shape(&groups),
            vec![
                (Kind::Project(0), vec![(1, None), (6, None), (3, Some("app-fix".into()))]),
                (Kind::Project(1), vec![]),
                (Kind::Repo(0, PathBuf::from("/g/Alpha")), vec![(7, None)]),
                (Kind::Repo(0, PathBuf::from("/g/zeta")), vec![(4, None)]),
                (Kind::Other(0), vec![(2, None)]),
                (Kind::Other(1), vec![(5, None)]),
            ],
            "the project's own rows, then its worktree's; repositories by name; Other per host"
        );
        assert_eq!(groups[0].rows[2].index, 2, "each row keeps its place in the person's order");
    }

    #[test]
    fn a_repository_with_worktrees_is_one_project() {
        let p = |s: &'static str| Path::new(s);
        let rows = [
            Row { key: 1, host: 0u16, cwd: p("/g/api-fix"), repo: Some((p("/g/api"), p("/g/api-fix"))) },
            Row { key: 2, host: 0, cwd: p("/g/api"), repo: Some((p("/g/api"), p("/g/api"))) },
        ];
        let groups = groups(rows, &[]);
        assert_eq!(
            shape(&groups),
            vec![(Kind::Repo(0, PathBuf::from("/g/api")), vec![(2, None), (1, Some("api-fix".into()))])]
        );
    }

    #[test]
    fn a_worktree_is_named_after_what_it_adds_to_its_project() {
        let own = Path::new("/g/golove-frontend");
        assert_eq!(worktree_name(Path::new("/g/golove-frontend-feed-sound"), own), "feed-sound");
        assert_eq!(worktree_name(Path::new("/w/golove-frontend/839e5373"), own), "839e5373");
        assert_eq!(worktree_name(Path::new("/g/golove-frontend"), own), "golove-frontend");
    }
}
