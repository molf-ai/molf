//! The list as folders (S12, D290): which project a session is filed
//! under, and under it which worktree. Not an automaton: a function of the
//! list, the person's projects and where each session's terminal is.
//!
//! A session goes, in this order of preference, under:
//!
//! 1. the person's project whose folder or worktree holds its folder — the
//!    deepest one — unless another repository lies in between (D441); or
//!    whose folder is the session's repository, for a worktree of it that
//!    lives elsewhere;
//! 2. else its repository, as a project of its own (automatic);
//! 3. else "Other", one per host.
//!
//! A past conversation goes under a folder of the list by the whole first
//! rule, the same [`folder_of`]: what a session there would be filed under,
//! in a worktree beside its project's folder too (D446).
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

/// Whether a project's folder `held`, which holds a row's folder, takes the
/// row, given the repository the row is in — its root and its checkout
/// (D441). Not when that is another repository nested inside the folder:
/// `~/Git` holds `~/Git/app`, a repository of its own, and would otherwise
/// swallow every session and conversation of it. A row in no repository,
/// in the checkout the folder is or is inside of (a package of a monorepo),
/// or in a worktree of the folder's own repository (`.claude/worktrees`
/// inside it) is the folder's.
///
/// The checkout holds the row's folder, as `held` does, so one of the two
/// holds the other: the repository lies in between when its checkout is
/// strictly inside `held` and its root is neither `held` nor above it.
fn claims(held: &Path, repo: Option<(&Path, &Path)>) -> bool {
    let Some((root, worktree)) = repo else { return true };
    held.starts_with(worktree) || held.starts_with(root)
}

/// The person's project of `host` holding `cwd` — the deepest, and of two
/// as deep the first — with the worktree it is in when that is not the
/// project's own folder. `repo` is the repository `cwd` is in, its root and
/// its checkout, as the daemon says: a folder does not hold what is in
/// another repository nested inside it (D441). `None` — no repository, or
/// a daemon that does not say — leaves the folder alone to decide.
pub fn project_of<H: PartialEq>(
    projects: &[Folders<H>],
    host: &H,
    cwd: &Path,
    repo: Option<(&Path, &Path)>,
) -> Option<(usize, Option<PathBuf>)> {
    let mut best: Option<(usize, usize, Option<PathBuf>)> = None;
    for (index, project) in projects.iter().enumerate().filter(|(_, project)| project.host == *host) {
        for (n, folder) in project.folders.iter().enumerate() {
            let Some((depth, held)) = holds(folder, cwd) else { continue };
            if !claims(&held, repo) {
                continue;
            }
            if best.as_ref().is_none_or(|(_, deepest, _)| depth > *deepest) {
                best = Some((index, depth, (n > 0).then_some(held)));
            }
        }
    }
    best.map(|(index, _, worktree)| (index, worktree))
}

/// The person's project of `host` a row at `cwd` in `repo` goes under —
/// the whole first rule of S12: the folder that holds it ([`project_of`]),
/// else the project whose own folder is the root of its repository, for a
/// worktree of it that lives elsewhere — with the worktree it is in when
/// that is not the project's own folder. The list files its sessions by it
/// and the conversations by it too (D446): a conversation in a worktree
/// beside the repository's project, `~/Git/app-fix` of `~/Git/app`, is
/// that project's, as its session would be — not lost because the `~/Git`
/// around it no longer takes it (D441). Of a list's folders, a repository
/// no project holds has its root as its own folder, and is found the same
/// way.
pub fn folder_of<H: PartialEq>(
    projects: &[Folders<H>],
    host: &H,
    cwd: &Path,
    repo: Option<(&Path, &Path)>,
) -> Option<(usize, Option<PathBuf>)> {
    // A project's own folder, to know a worktree of it elsewhere by its
    // repository.
    let own = |index: usize| projects[index].folders.first().map(|f| PathBuf::from(f.trim_end_matches('/')));
    if let Some((project, worktree)) = project_of(projects, host, cwd, repo) {
        return Some((project, worktree.or_else(|| linked(repo, &own(project).unwrap_or_default()))));
    }
    let (root, _) = repo?;
    let project = (0..projects.len()).find(|i| projects[*i].host == *host && own(*i).as_deref() == Some(root))?;
    Some((project, linked(repo, &own(project).unwrap_or_default())))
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
    for (index, row) in rows.into_iter().enumerate() {
        if let Some((project, worktree)) = folder_of(projects, &row.host, row.cwd, row.repo) {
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

/// The space of the window a folder of the list is (W13): a project by its
/// own folder on its host, a repository by its root — the same key, so a
/// repository kept as a project stays the same space — and "Other" by its
/// host alone.
pub fn space(kind: &Kind<u16>, projects: &[Folders<u16>]) -> Option<molf_layout::Space> {
    match kind {
        Kind::Project(index) => {
            let project = projects.get(*index)?;
            Some(space_at(project.host, Some(Path::new(project.folders.first()?))))
        }
        Kind::Repo(host, root) => Some(space_at(*host, Some(root))),
        Kind::Other(host) => Some(space_at(*host, None)),
    }
}

/// The space of a folder at `root` on `host`; "Other" without a root. A
/// slash at the end is not part of the key: `/app/` is the project `/app`.
pub fn space_at(host: u16, root: Option<&Path>) -> molf_layout::Space {
    let root = root.map(|root| {
        let text = root.display().to_string();
        let trimmed = text.trim_end_matches('/');
        if trimmed.is_empty() { "/".to_string() } else { trimmed.to_string() }
    });
    molf_layout::Space { host, root }
}

/// A project's mark as `projects[].icon` writes it (S12, D393): a Lucide
/// icon by its name, a website's favicon by its domain
/// (`favicon:goloveai.com`), or an image by its address
/// (`url:https://…/logo.png`). An image is drawn once the window has it;
/// until then, and when it cannot be had, the name's first letter stands in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    Lucide(String),
    Favicon(String),
    Url(String),
}

/// Where a favicon is asked for: the service Orca's favicons came from, which
/// finds a site's icon however the site names it and answers a PNG of the
/// size asked. A site's own `/favicon.ico` is often missing, or an ICO of
/// many sizes, or named only in its HTML.
const FAVICONS: &str = "https://www.google.com/s2/favicons?sz=64&domain=";

impl Mark {
    /// `icon` as the settings have it; `None` for an image whose domain or
    /// address the window would not fetch — it shows the initial.
    pub fn parse(icon: &str) -> Option<Mark> {
        let icon = icon.trim();
        if let Some(domain) = icon.strip_prefix("favicon:") {
            return domain_of(domain).map(Mark::Favicon);
        }
        if let Some(url) = icon.strip_prefix("url:") {
            return https(url).map(|url| Mark::Url(url.to_string()));
        }
        Some(Mark::Lucide(icon.to_string()))
    }

    /// What `projects[].icon` says for it.
    pub fn setting(&self) -> String {
        match self {
            Mark::Lucide(name) => name.clone(),
            Mark::Favicon(domain) => format!("favicon:{domain}"),
            Mark::Url(url) => format!("url:{url}"),
        }
    }

    /// The address of its image; `None` for an icon of the catalogue.
    pub fn image(&self) -> Option<String> {
        match self {
            Mark::Lucide(_) => None,
            Mark::Favicon(domain) => Some(format!("{FAVICONS}{domain}")),
            Mark::Url(url) => Some(url.clone()),
        }
    }

    /// An image of Orca's (`repoIcon.src`) as a mark: its favicon service's
    /// address by the domain it asks about, any other `https` address as it
    /// is. A `data:` image or plain `http` is none.
    pub fn of_image(src: &str) -> Option<Mark> {
        let src = src.trim();
        let rest = https(src)?.strip_prefix("https://")?;
        let (host, query) = rest.split_once('?').unwrap_or((rest, ""));
        let service = matches!(host, "www.google.com/s2/favicons" | "google.com/s2/favicons");
        let domain = query.split('&').find_map(|pair| pair.strip_prefix("domain="));
        match (service, domain.and_then(domain_of)) {
            (true, Some(domain)) => Some(Mark::Favicon(domain)),
            _ => Some(Mark::Url(src.to_string())),
        }
    }
}

/// A domain as a person may type it — `GoloveAI.com`, `https://goloveai.com/`,
/// `www.goloveai.com/app` — reduced to its host, lower case; `None` for
/// anything that is not one. Letters, digits, `-` and `.` only, so the
/// address it goes into says nothing else.
pub fn domain_of(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let typed = typed.strip_prefix("https://").or_else(|| typed.strip_prefix("http://")).unwrap_or(typed);
    let host = typed.split(['/', '?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    let labels_fine = host.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    (host.contains('.') && host.len() <= 253 && labels_fine).then(|| host.to_string())
}

/// `url` when it is an `https` address with a host, and nothing a shell or
/// a command line would read as more than one word.
pub fn https(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let plain = url.bytes().all(|b| b.is_ascii_graphic());
    (plain && !host.is_empty() && url.len() <= 2048).then_some(url)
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
        project_of(projects, &host, Path::new(cwd), None).map(|(index, _)| index)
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
        let found = project_of(&projects, &0, Path::new("/g/golove-frontend-feed-sound/src"), None);
        assert_eq!(found, Some((0, Some(PathBuf::from("/g/golove-frontend-feed-sound")))));
        assert_eq!(of(&projects, 0, "/g/golove-frontend-other"), None, "only the folders named");
        let pattern = project_of(&projects, &0, Path::new("/g/seoffy-new-branch/src"), None);
        assert_eq!(pattern, Some((1, Some(PathBuf::from("/g/seoffy-new-branch")))), "a pattern takes later ones");
        assert_eq!(of(&projects, 0, "/g/seoffy-templates/x"), Some(2), "a project of its own is deeper than a pattern");
        assert_eq!(
            project_of(&projects, &0, Path::new("/g/seoffy"), None),
            Some((1, None)),
            "the project's own folder"
        );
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

    /// D441: a project at `~/Git` holds the folders of many repositories,
    /// and a session in one of them is under that repository, not under
    /// the project — its worktree beside it too. What is in no repository
    /// stays the project's; a project that is a repository keeps its
    /// subfolders and its worktrees, beside it and inside it, but not a
    /// repository of its own inside it; a package of a monorepo keeps its
    /// folder.
    #[test]
    fn a_repository_nested_in_a_project_s_folder_is_not_the_project_s() {
        let projects =
            [project(0, &["/h/Git"]), project(0, &["/w/app", "/w/app-fix"]), project(0, &["/m/mono/packages/web"])];
        let p = |s: &'static str| Path::new(s);
        let own = |s: &'static str| Some((p(s), p(s)));
        let claude = "/w/app/.claude/worktrees/wf_1";
        let rows = [
            Row { key: 1, host: 0u16, cwd: p("/h/Git/a/src"), repo: own("/h/Git/a") },
            Row { key: 2, host: 0, cwd: p("/h/Git"), repo: None },
            Row { key: 3, host: 0, cwd: p("/h/Git/notes"), repo: None },
            Row { key: 4, host: 0, cwd: p("/w/app/src/deep"), repo: own("/w/app") },
            Row { key: 5, host: 0, cwd: p("/w/app-fix"), repo: Some((p("/w/app"), p("/w/app-fix"))) },
            Row { key: 6, host: 0, cwd: p(claude), repo: Some((p("/w/app"), p(claude))) },
            Row { key: 7, host: 0, cwd: p("/w/app/vendor/lib"), repo: own("/w/app/vendor/lib") },
            Row { key: 8, host: 0, cwd: p("/m/mono/packages/web/src"), repo: own("/m/mono") },
            Row { key: 9, host: 0, cwd: p("/h/Git/a-fix"), repo: Some((p("/h/Git/a"), p("/h/Git/a-fix"))) },
        ];
        assert_eq!(
            shape(&groups(rows, &projects)),
            vec![
                (Kind::Project(0), vec![(2, None), (3, None)]),
                (Kind::Project(1), vec![(4, None), (6, Some("wf_1".into())), (5, Some("app-fix".into()))]),
                (Kind::Project(2), vec![(8, None)]),
                (Kind::Repo(0, PathBuf::from("/h/Git/a")), vec![(1, None), (9, Some("a-fix".into()))]),
                (Kind::Repo(0, PathBuf::from("/w/app/vendor/lib")), vec![(7, None)]),
            ],
            "nested repositories under their own heads, the rest under the projects"
        );

        // A conversation, filed by the list's folders: the repository's
        // head once it has one, never the project around it; without a
        // word from the daemon, by the folder as before.
        let nested = own("/h/Git/a");
        assert_eq!(project_of(&projects, &0, p("/h/Git/a/src"), nested), None);
        assert_eq!(project_of(&projects, &0, p("/h/Git/a/src"), None), Some((0, None)), "a daemon that does not say");
        let list = [project(0, &["/h/Git"]), project(0, &["/h/Git/a"])];
        assert_eq!(project_of(&list, &0, p("/h/Git/a/src"), nested), Some((1, None)));
        assert_eq!(project_of(&list, &0, p("/h/Git/b"), None), Some((0, None)), "a folder in no repository");
    }

    /// D446: a conversation is filed by the whole first rule, as a session
    /// is: one in a worktree beside a project's repository — which the
    /// `/g` around it does not take (D441) and no folder of the project
    /// holds — is that project's, in its worktree, not `/g`'s and not
    /// nobody's.
    #[test]
    fn a_worktree_beside_its_project_is_the_project_s_by_its_root() {
        let p = |s: &'static str| Path::new(s);
        let projects = [project(0, &["/g"]), project(0, &["/g/app"])];
        let fix = Some((p("/g/app"), p("/g/app-fix")));
        assert_eq!(project_of(&projects, &0, p("/g/app-fix/src"), fix), None, "no folder holds it");
        assert_eq!(folder_of(&projects, &0, p("/g/app-fix/src"), fix), Some((1, Some(PathBuf::from("/g/app-fix")))));
        assert_eq!(folder_of(&projects, &1, p("/g/app-fix/src"), fix), None, "another host's project");
        let mono = Some((p("/g/app"), p("/g/app")));
        assert_eq!(folder_of(&projects, &0, p("/g/app/src"), mono), Some((1, None)), "by its folder first");
        assert_eq!(folder_of(&projects, &0, p("/g/notes"), None), Some((0, None)));
    }

    /// D393: a mark is a Lucide name, a favicon by its domain or an image by
    /// its `https` address; Orca's favicon addresses become the domain.
    #[test]
    fn a_mark_is_an_icon_a_favicon_or_an_image() {
        assert_eq!(Mark::parse("sparkles"), Some(Mark::Lucide("sparkles".into())));
        let golove = Mark::parse("favicon:GoloveAI.com").unwrap();
        assert_eq!(golove, Mark::Favicon("goloveai.com".into()));
        assert_eq!(golove.setting(), "favicon:goloveai.com");
        assert_eq!(golove.image().unwrap(), "https://www.google.com/s2/favicons?sz=64&domain=goloveai.com");
        assert_eq!(Mark::parse("favicon:https://www.undress.app/x?y"), Some(Mark::Favicon("www.undress.app".into())));
        assert_eq!(Mark::parse("favicon:not a domain"), None);
        assert_eq!(Mark::parse("favicon:evil.com&sz=1"), None, "nothing but a host goes into the address");
        assert_eq!(Mark::parse("favicon:localhost"), None, "a domain has a dot");
        let logo = Mark::parse("url:https://example.com/logo.png").unwrap();
        assert_eq!(logo.image().as_deref(), Some("https://example.com/logo.png"));
        assert_eq!(Mark::parse("url:http://example.com/logo.png"), None, "https only");
        assert_eq!(Mark::parse("url:https://example.com/a b.png"), None, "one word");
        assert_eq!(Mark::Lucide("x".into()).image(), None);

        let orca = "https://www.google.com/s2/favicons?domain=dreamaichat.com&sz=64";
        assert_eq!(Mark::of_image(orca), Some(Mark::Favicon("dreamaichat.com".into())));
        assert_eq!(
            Mark::of_image("https://cdn.example.com/i.svg"),
            Some(Mark::Url("https://cdn.example.com/i.svg".into()))
        );
        assert_eq!(Mark::of_image("data:image/png;base64,AAAA"), None);
        assert_eq!(domain_of("goloveai.com."), Some("goloveai.com".into()));
        assert_eq!(domain_of("-bad.com"), None);
    }

    /// W13: a project and the repository of its folder are one space, so
    /// keeping a repository as a project loses no tab; "Other" is per host.
    #[test]
    fn a_project_and_its_repository_are_one_space() {
        let projects = [project(0, &["/g/api/", "/g/api-fix"]), project(1, &["/g/api"])];
        let kept = space(&Kind::Project(0), &projects).unwrap();
        assert_eq!(kept, space(&Kind::Repo(0, PathBuf::from("/g/api")), &projects).unwrap());
        assert_eq!(kept.root.as_deref(), Some("/g/api"));
        assert_ne!(kept, space(&Kind::Project(1), &projects).unwrap(), "the same path on another host");
        assert_eq!(space(&Kind::Other(1), &projects), Some(molf_layout::Space { host: 1, root: None }));
        assert_eq!(space(&Kind::Project(7), &projects), None);
        assert_eq!(space_at(0, Some(Path::new("/"))).root.as_deref(), Some("/"));
    }

    #[test]
    fn a_worktree_is_named_after_what_it_adds_to_its_project() {
        let own = Path::new("/g/golove-frontend");
        assert_eq!(worktree_name(Path::new("/g/golove-frontend-feed-sound"), own), "feed-sound");
        assert_eq!(worktree_name(Path::new("/w/golove-frontend/839e5373"), own), "839e5373");
        assert_eq!(worktree_name(Path::new("/g/golove-frontend"), own), "golove-frontend");
    }
}
