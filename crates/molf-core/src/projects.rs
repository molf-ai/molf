//! Which project a session is filed under, and the list in its groups (S12,
//! D287). Not an automaton: a function of the list, the projects and where
//! each session's terminal is. The projects are the client's settings; a
//! project's folders are on one host, so only that host's projects can hold
//! a session.
//!
//! Membership is by folder alone, decided anew on every draw: `cd` moves a
//! session to another project and back, and nothing is stored about it. The
//! archive kept a manual "home" per session in the daemon (P29, D57); that
//! is a protocol change and a second truth beside the folder, for a list
//! that only groups.

use std::path::Path;

/// One project as the grouping sees it: its host and its folders, the main
/// one first. A folder ending in `*` holds every path that starts with the
/// rest — worktrees made after the project was added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders<H> {
    pub host: H,
    pub folders: Vec<String>,
}

/// How deep `folder` holds `cwd` — the length of what matched — or `None`
/// when it does not hold it.
fn depth(folder: &str, cwd: &Path) -> Option<usize> {
    if let Some(prefix) = folder.strip_suffix('*') {
        // Text, not components: `app-*` is written to take `app-fix`.
        let cwd = cwd.to_str()?;
        return (prefix.starts_with('/') && cwd.starts_with(prefix)).then_some(prefix.len());
    }
    if folder.is_empty() {
        return None;
    }
    let trimmed = folder.trim_end_matches('/');
    let folder = Path::new(if trimmed.is_empty() { "/" } else { trimmed });
    // Components, not text: `/src/app` does not hold `/src/app-fix`, which
    // is the sibling worktree a project names on purpose when it wants it.
    (folder.has_root() && cwd.starts_with(folder)).then_some(trimmed.len())
}

/// The project of `host` holding `cwd`: the deepest when several do — a
/// project inside another one takes its own sessions — and of two as deep
/// the first in the list.
pub fn project_of<H: PartialEq>(projects: &[Folders<H>], host: &H, cwd: &Path) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None;
    for (index, project) in projects.iter().enumerate().filter(|(_, project)| project.host == *host) {
        let Some(found) = project.folders.iter().filter_map(|folder| depth(folder, cwd)).max() else { continue };
        if best.is_none_or(|(_, deepest)| found > deepest) {
            best = Some((index, found));
        }
    }
    best.map(|(index, _)| index)
}

/// A part of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Pinned,
    /// The project at this index of the list of projects given.
    Project(usize),
    /// Every other row that is not pinned: "Other" beside projects,
    /// "Sessions" without them.
    Other,
}

impl Section {
    pub fn pinned(self) -> bool {
        self == Section::Pinned
    }
}

/// A section and its rows, each with its place in the person's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group<K> {
    pub section: Section,
    pub rows: Vec<(usize, K)>,
}

/// One row of the list, as much of it as the grouping reads.
#[derive(Debug, Clone, Copy)]
pub struct Row<'a, K, H> {
    pub key: K,
    pub host: H,
    pub cwd: &'a Path,
    pub pinned: bool,
}

/// The list in its groups (S12): the pinned rows first, as they are — a pin
/// is the person's "keep it on top", whatever its folder (D115); then a
/// group per project in the order given, empty ones too, so that their "+"
/// is there; then the rest. Inside a group, the person's order.
pub fn groups<'a, K: Copy, H: PartialEq + 'a>(
    rows: impl IntoIterator<Item = Row<'a, K, H>>,
    projects: &[Folders<H>],
) -> Vec<Group<K>> {
    let mut pinned = Group { section: Section::Pinned, rows: Vec::new() };
    let mut filed: Vec<Group<K>> =
        (0..projects.len()).map(|index| Group { section: Section::Project(index), rows: Vec::new() }).collect();
    let mut other = Group { section: Section::Other, rows: Vec::new() };
    for (index, row) in rows.into_iter().enumerate() {
        let group = if row.pinned {
            &mut pinned
        } else {
            match project_of(projects, &row.host, row.cwd) {
                Some(project) => &mut filed[project],
                None => &mut other,
            }
        };
        group.rows.push((index, row.key));
    }
    std::iter::once(pinned).chain(filed).chain(std::iter::once(other)).collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn project(host: u16, folders: &[&str]) -> Folders<u16> {
        Folders { host, folders: folders.iter().map(|f| f.to_string()).collect() }
    }

    fn of(projects: &[Folders<u16>], host: u16, cwd: &str) -> Option<usize> {
        project_of(projects, &host, Path::new(cwd))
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
        assert_eq!(of(&projects, 0, "/g/golove-frontend-feed-sound/src"), Some(0));
        assert_eq!(of(&projects, 0, "/g/golove-frontend-other"), None, "only the folders named");
        assert_eq!(of(&projects, 0, "/g/seoffy-new-branch"), Some(1), "a pattern takes worktrees made later");
        assert_eq!(of(&projects, 0, "/g/seoffy-templates/x"), Some(2), "a project of its own is deeper than a pattern");
        assert_eq!(of(&projects, 0, "/g/seoffy"), Some(1));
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

    #[test]
    fn the_list_in_groups_pinned_first_then_projects_then_the_rest() {
        let projects = [project(0, &["/a"]), project(0, &["/b"]), project(1, &["/a"])];
        let cwd: Vec<PathBuf> = ["/a/1", "/x", "/a", "/b", "/a/2", "/x"].iter().map(PathBuf::from).collect();
        let pins = [false, false, true, false, false, false];
        let hosts = [0, 0, 0, 0, 0, 1];
        let rows = (0..6).map(|i| Row { key: i * 10, host: hosts[i], cwd: &cwd[i], pinned: pins[i] });
        let groups = groups(rows, &projects);
        let shape: Vec<(Section, Vec<usize>)> =
            groups.iter().map(|g| (g.section, g.rows.iter().map(|(_, key)| *key).collect())).collect();
        assert_eq!(
            shape,
            vec![
                (Section::Pinned, vec![20]),
                (Section::Project(0), vec![0, 40]),
                (Section::Project(1), vec![30]),
                (Section::Project(2), vec![]),
                (Section::Other, vec![10, 50]),
            ],
            "a pin stays on top whatever its folder; an empty project is still there"
        );
        assert_eq!(groups[1].rows, vec![(0, 0), (4, 40)], "each row keeps its place in the person's order");
    }

    #[test]
    fn without_projects_the_list_is_pinned_and_the_rest() {
        let cwd = PathBuf::from("/a");
        let rows =
            [Row { key: 1, host: 0u16, cwd: &cwd, pinned: true }, Row { key: 2, host: 0, cwd: &cwd, pinned: false }];
        let groups = groups(rows, &[]);
        assert_eq!(
            groups,
            vec![
                Group { section: Section::Pinned, rows: vec![(0, 1)] },
                Group { section: Section::Other, rows: vec![(1, 2)] }
            ]
        );
    }
}
