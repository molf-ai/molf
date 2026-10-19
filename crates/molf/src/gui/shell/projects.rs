//! The projects of `settings.json` against the window's hosts (S12, D290):
//! which of them the list shows, the list in its groups, and the edits that
//! add a project, a folder of one, or take one out. An edit writes the
//! whole list back, as `hosts` is written; the entries go back as they
//! were read, so a field this build does not know survives a click.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use gpui_kit::Context;
use molf_core::projects::{self, Filed, Folders, Group, Kind, Row};
use molf_layout::Place;
use molf_proto::{Call, CallResult, Conversation, InputEvent, RepoWorktrees, Spawn, WirePath, Worktree};
use molf_settings::Edit;
use serde_json::{Map, Value, json};

use crate::gui::{
    shell::Shell,
    table::{HostId, Key, LOCAL},
};

/// How many conversations a daemon is asked for per folder (S13); the
/// list shows `sidebar.conversations` of them per project.
const ASKED: u16 = 8;

/// The colours a project's mark is chosen from (S12): Tokyo Night's
/// accents, and Orca's pink.
pub const COLORS: [u32; 10] =
    [0x7aa2f7, 0x7dcfff, 0xbb9af7, 0x9ece6a, 0xe0af68, 0xf7768e, 0xff9e64, 0x73daca, 0xc0caf5, 0xec4899];

/// The mark of a project that has none of its own.
pub const DEFAULT_ICON: &str = "folder-git-2";

/// The mark of "Other".
pub const OTHER_ICON: &str = "folder";

/// A colour of [`COLORS`] for a project without one, the same for the same
/// name every time: projects told apart at a glance before anyone chose.
pub fn default_color(name: &str) -> u32 {
    // FNV-1a: stable across builds and machines, unlike the std hasher.
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    COLORS[(hash % COLORS.len() as u64) as usize]
}

/// A folder of the list as it is drawn (S12, D290).
#[derive(Debug, Clone)]
pub struct ListFolder {
    pub kind: Kind<HostId>,
    pub host: HostId,
    /// The project's name, or the repository's folder's; empty for "Other".
    pub name: String,
    /// Where its "+" opens a terminal; none for "Other".
    pub root: Option<PathBuf>,
    /// The folders that hold its sessions and conversations, the root first.
    pub folders: Vec<String>,
    /// A Lucide icon by its name, and its colour.
    pub icon: String,
    pub color: u32,
    /// Its entry in `projects`, for a project of the person's.
    pub project: Option<Shown>,
    pub rows: Vec<Filed<Key>>,
}

/// The past conversations of each host under its projects' folders, as its
/// daemon last said (S13).
#[derive(Default)]
pub(in crate::gui) struct Conversations {
    by_host: HashMap<HostId, Vec<Conversation>>,
    /// The folders last asked about, per host: a change of the settings
    /// that leaves them as they were — the zoom, the theme — asks nothing.
    asked: HashMap<HostId, Vec<String>>,
    /// Deleted from here and not put back (D444), by host and id: out of
    /// the list at once, and out of an answer that was on its way before
    /// the daemon moved the files.
    deleted: HashSet<(HostId, String)>,
}

impl Conversations {
    /// Conversation `id` of `host` out of the list, ahead of its daemon.
    pub(in crate::gui) fn delete(&mut self, host: HostId, id: &str) {
        self.deleted.insert((host, id.to_string()));
    }

    /// Back in the list once its daemon lists it again: put back, or the
    /// delete refused.
    pub(in crate::gui) fn undelete(&mut self, host: HostId, id: &str) {
        self.deleted.remove(&(host, id.to_string()));
    }

    fn deleted(&self, host: HostId, id: &str) -> bool {
        !self.deleted.is_empty() && self.deleted.contains(&(host, id.to_string()))
    }
}

/// Every worktree of the repositories the list's folders are, per host, as
/// its daemon last said (D332). Asked again when a host comes back, when
/// the folders or the sessions' worktrees change, when a worktree is made
/// or removed here, and when a window comes back to the person — never on
/// a timer.
#[derive(Default)]
pub(in crate::gui) struct Worktrees {
    by_host: HashMap<HostId, Vec<RepoWorktrees>>,
    /// What each host was last asked about: its folders, then the
    /// worktrees its sessions were in.
    asked: HashMap<HostId, Vec<String>>,
    /// When a window coming back to the person last asked.
    returned: Option<std::time::Instant>,
}

/// How often a window coming back asks again, at most: switching between
/// two windows asks once, not at every switch.
const RETURN_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

impl Worktrees {
    /// A host out of the window.
    pub(in crate::gui) fn forget(&mut self, host: HostId) {
        self.by_host.remove(&host);
        self.asked.remove(&host);
    }
}

/// A worktree's line under its project (D290, D332): one sessions work in,
/// or one the host's git lists.
#[derive(Debug, Clone, PartialEq)]
pub struct WorktreeLine {
    pub path: PathBuf,
    /// Its branch, as git or the session's repository says it.
    pub branch: Option<String>,
    /// How many of the folder's rows are in it.
    pub sessions: usize,
}

/// Whether a worktree is a tool's own rather than the person's (D332):
/// Claude Code's under `.claude/worktrees`, those tools keep under
/// `~/worktrees`, and those git keeps locked or would prune. The list
/// leaves them out while nobody works in them.
pub fn tools_own(worktree: &Worktree, home: Option<&Path>) -> bool {
    let path = worktree.path.as_path();
    let parts: Vec<_> = path.components().collect();
    let claude = parts.windows(2).any(|pair| pair[0].as_os_str() == ".claude" && pair[1].as_os_str() == "worktrees");
    let kept = home.is_some_and(|home| path.starts_with(home.join("worktrees")));
    claude || kept || worktree.locked || worktree.prunable
}

/// The worktree lines of a folder (D332): those its rows are in, in their
/// order, then every other worktree `listed` for it, by folder — a tool's
/// own only with `all`. The project's own folder and the main checkout
/// have no line: their rows are the project's.
pub fn worktree_lines(
    folder: &ListFolder,
    listed: Option<&RepoWorktrees>,
    home: Option<&Path>,
    all: bool,
) -> Vec<WorktreeLine> {
    let mut lines: Vec<WorktreeLine> = Vec::new();
    for row in &folder.rows {
        let Some(path) = &row.worktree else { continue };
        match lines.iter_mut().find(|line| &line.path == path) {
            Some(line) => line.sessions += 1,
            None => lines.push(WorktreeLine { path: path.clone(), branch: None, sessions: 1 }),
        }
    }
    let Some(listed) = listed else { return lines };
    let mut idle: Vec<WorktreeLine> = Vec::new();
    for worktree in &listed.worktrees {
        let path = worktree.path.as_path();
        if folder.root.as_deref() == Some(path) || listed.repo.as_path() == path {
            continue;
        }
        match lines.iter_mut().find(|line| line.path == path) {
            Some(line) => line.branch = worktree.branch.clone(),
            None if all || !tools_own(worktree, home) => {
                idle.push(WorktreeLine { path: path.to_path_buf(), branch: worktree.branch.clone(), sessions: 0 })
            }
            None => {}
        }
    }
    idle.sort_by(|a, b| a.path.cmp(&b.path));
    lines.extend(idle);
    lines
}

/// A project of the settings as the list shows it: on a host the window
/// has, its folders with `~` taken for that host's home.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    /// Its place in `projects`: what an edit names.
    pub index: usize,
    pub host: HostId,
    pub name: String,
    /// Its folder as the file says it: what names it for a removal.
    pub path: String,
    /// The folder a new terminal of the project opens in.
    pub root: PathBuf,
    /// The root first, then its worktrees.
    pub folders: Vec<String>,
    pub color: Option<u32>,
    /// A Lucide icon by its name; drawn only when it is shipped.
    pub icon: Option<String>,
}

/// Why a folder was not added.
#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// Neither `/…` nor `~…`: a folder of another machine has no "here" to
    /// be relative to.
    NotAbsolute,
    /// The folder is that project's already.
    Known(String),
}

/// `~` and `~/…` from `home`; anything else as it is. Without a home yet —
/// a host not connected — the folder stays as written and holds nothing.
fn expand(folder: &str, home: Option<&Path>) -> String {
    let rest = match folder.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => rest,
        _ => return folder.to_string(),
    };
    match home {
        Some(home) => format!("{}{rest}", home.display()),
        None => folder.to_string(),
    }
}

/// A folder as it is written into the file: trimmed, without a slash at
/// its end; `None` when it is not one a project can name.
fn written_folder(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let folder = if typed.len() > 1 { typed.trim_end_matches('/') } else { typed };
    (folder.starts_with('/') || folder == "~" || folder.starts_with("~/")).then(|| folder.to_string())
}

/// What is typed to resume `conversation`, Enter and all, with `command`
/// — `agent.command`, the person's flags with it (D318) — when that runs
/// Claude Code, else plain `claude`; `None` for an id that is not one
/// Claude Code makes — it is a file name on the host, and goes into a
/// shell.
fn resume_line(conversation: &Conversation, command: Option<&str>) -> Option<String> {
    let id = &conversation.id;
    let plain = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !plain || conversation.agent != "claude" {
        return None;
    }
    let config = match &conversation.config_dir {
        Some(dir) => format!("CLAUDE_CONFIG_DIR='{}' ", dir.display().replace('\'', r"'\''")),
        None => String::new(),
    };
    let claude = command.filter(|command| crate::gui::worktrees::runs_claude(command)).unwrap_or("claude");
    Some(format!("{config}{claude} --resume {id}\r"))
}

/// A folder's folders and the worktrees its rows are in: what its
/// conversations are asked for and filed by (S13).
fn with_worktrees(mut folders: Vec<String>, rows: &[Filed<Key>]) -> Vec<String> {
    for worktree in rows.iter().filter_map(|row| row.worktree.as_ref()) {
        let worktree = worktree.display().to_string();
        if !folders.contains(&worktree) {
            folders.push(worktree);
        }
    }
    folders
}

/// What a project is called when the person names nothing: its folder's
/// last part.
fn folder_name(folder: &str) -> String {
    folder.trim_end_matches(['/', '*']).rsplit('/').next().filter(|name| !name.is_empty()).unwrap_or(folder).to_string()
}

impl Shell {
    /// The host a project names: none, or this machine's hostname, is this
    /// machine; any other name one of `hosts`. A name the window has no
    /// host for leaves the project out of the list.
    fn project_host(&self, named: Option<&str>) -> Option<HostId> {
        match named {
            None => Some(LOCAL),
            Some(name) => self.hosts().into_iter().find(|host| self.host_key(*host) == name),
        }
    }

    /// The projects the list shows: those on a host the window has, in the
    /// order of `projects`.
    pub fn projects(&self) -> Vec<Shown> {
        self.settings()
            .projects
            .iter()
            .enumerate()
            .filter_map(|(index, project)| {
                let host = self.project_host(project.host.as_deref())?;
                let home = self.home_of(host);
                let folders: Vec<String> = std::iter::once(&project.path)
                    .chain(&project.worktrees)
                    .map(|folder| expand(folder.trim(), home))
                    .collect();
                Some(Shown {
                    index,
                    host,
                    name: project.name.clone(),
                    path: project.path.clone(),
                    root: PathBuf::from(&folders[0]),
                    folders,
                    color: project.color.map(|color| color.rgb()),
                    icon: project.icon.clone(),
                })
            })
            .collect()
    }

    /// The list as folders (S12, D290): the person's projects, the
    /// repositories none of them holds, "Other" of each host — each with
    /// its rows, its name and its mark.
    pub fn list_folders(&self) -> Vec<ListFolder> {
        let shown = self.projects();
        let folders: Vec<Folders<HostId>> =
            shown.iter().map(|project| Folders { host: project.host, folders: project.folders.clone() }).collect();
        let sessions = self.sessions();
        let rows = sessions.iter().map(|(key, info)| Row {
            key: *key,
            host: key.host,
            cwd: info.cwd.as_path(),
            repo: info.repo.as_ref().map(|repo| (repo.root.as_path(), repo.worktree.as_path())),
        });
        projects::groups(rows, &folders)
            .into_iter()
            .map(|Group { kind, rows }| match &kind {
                Kind::Project(i) => {
                    let project = shown[*i].clone();
                    let name = project.name.clone();
                    ListFolder {
                        host: project.host,
                        root: Some(project.root.clone()),
                        folders: with_worktrees(project.folders.clone(), &rows),
                        icon: project.icon.clone().unwrap_or_else(|| DEFAULT_ICON.into()),
                        color: project.color.unwrap_or_else(|| default_color(&name)),
                        name,
                        project: Some(project),
                        kind,
                        rows,
                    }
                }
                Kind::Repo(host, root) => {
                    let name =
                        root.file_name().map_or_else(|| root.display().to_string(), |n| n.to_string_lossy().into());
                    ListFolder {
                        host: *host,
                        root: Some(root.clone()),
                        folders: with_worktrees(vec![root.display().to_string()], &rows),
                        icon: DEFAULT_ICON.into(),
                        color: default_color(&name),
                        name,
                        project: None,
                        kind,
                        rows,
                    }
                }
                Kind::Other(host) => ListFolder {
                    host: *host,
                    root: None,
                    folders: Vec::new(),
                    icon: OTHER_ICON.into(),
                    color: 0,
                    name: String::new(),
                    project: None,
                    kind,
                    rows,
                },
            })
            .collect()
    }

    /// Every row in the order the list shows them, folded folders too: the
    /// rows `ctrl-1..5` count (D109).
    pub fn listed(&self) -> Vec<Key> {
        self.list_folders().into_iter().flat_map(|folder| folder.rows).map(|row| row.key).collect()
    }

    /// A project's mark changed (S12): `icon` and `color` into its entry —
    /// for a repository no project holds yet, into a new entry that keeps
    /// it as a project.
    pub fn set_look(&mut self, folder: &ListFolder, icon: &str, color: u32, cx: &mut Context<Self>) {
        let color = format!("#{color:06x}");
        let mut list = self.written_projects();
        match &folder.project {
            Some(project) => {
                let Some(Value::Object(entry)) = list.get_mut(project.index) else { return };
                if entry.get("path").and_then(Value::as_str) != Some(project.path.as_str()) {
                    return;
                }
                entry.insert("icon".into(), json!(icon));
                entry.insert("color".into(), json!(color));
            }
            None => {
                let Some(mut entry) = self.repo_entry(folder) else { return };
                entry.insert("icon".into(), json!(icon));
                entry.insert("color".into(), json!(color));
                list.push(Value::Object(entry));
            }
        }
        self.edit_settings(vec![Edit::set(&["projects"], list)], cx);
    }

    /// A folder renamed in the list (D437), as a session is: its entry's
    /// `name`; a repository no project holds yet becomes one under the new
    /// name. A blank name, or the same one, changes nothing.
    pub fn rename_project(&mut self, folder: &ListFolder, name: &str, cx: &mut Context<Self>) {
        let name = name.trim();
        if name.is_empty() || name == folder.name {
            return;
        }
        let mut list = self.written_projects();
        match &folder.project {
            Some(project) => {
                let Some(Value::Object(entry)) = list.get_mut(project.index) else { return };
                if entry.get("path").and_then(Value::as_str) != Some(project.path.as_str()) {
                    return;
                }
                entry.insert("name".into(), json!(name));
            }
            None => {
                let Some(mut entry) = self.repo_entry(folder) else { return };
                entry.insert("name".into(), json!(name));
                list.push(Value::Object(entry));
            }
        }
        self.edit_settings(vec![Edit::set(&["projects"], list)], cx);
    }

    /// "Keep as project": a repository the list found by itself becomes an
    /// entry of `projects`, named and marked as it is shown.
    pub fn keep_repo(&mut self, folder: &ListFolder, cx: &mut Context<Self>) {
        let Some(entry) = self.repo_entry(folder) else { return };
        let mut list = self.written_projects();
        list.push(Value::Object(entry));
        self.edit_settings(vec![Edit::set(&["projects"], list)], cx);
    }

    /// The entry a repository folder would be in `projects`.
    fn repo_entry(&self, folder: &ListFolder) -> Option<Map<String, Value>> {
        let (Kind::Repo(host, root), None) = (&folder.kind, &folder.project) else { return None };
        let mut entry = Map::new();
        entry.insert("name".into(), json!(folder.name));
        if *host != LOCAL {
            entry.insert("host".into(), json!(self.host_key(*host)));
        }
        entry.insert("path".into(), json!(root.display().to_string()));
        Some(entry)
    }

    /// The entries of `projects` as the file has them now, unknown fields
    /// and all.
    fn written_projects(&self) -> Vec<Value> {
        let values = &self.config.settings.snapshot().values;
        values.get("projects").and_then(Value::as_array).cloned().unwrap_or_default()
    }

    /// Whether `folder` — as written — is already a project's on `host`,
    /// and whose.
    fn project_at(&self, host: HostId, folder: &str) -> Option<String> {
        let expanded = expand(folder, self.home_of(host));
        self.projects()
            .into_iter()
            .find(|project| project.host == host && project.folders.contains(&expanded))
            .map(|project| project.name)
    }

    /// Whether `typed` can be a new folder of a project on `host`: as it
    /// would be written, or why not. Asked by the dialog before it closes.
    pub fn check_folder(&self, host: HostId, typed: &str) -> Result<String, Refused> {
        let folder = written_folder(typed).ok_or(Refused::NotAbsolute)?;
        match self.project_at(host, &folder) {
            Some(name) => Err(Refused::Known(name)),
            None => Ok(folder),
        }
    }

    /// "Add project…" (S12): `folder` on `host` under `name` — the folder's
    /// own name when it is empty — at the end of `projects`.
    pub fn add_project(
        &mut self,
        host: HostId,
        folder: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), Refused> {
        let folder = self.check_folder(host, folder)?;
        let name = match name.trim() {
            "" => folder_name(&folder),
            name => name.to_string(),
        };
        let mut entry = Map::new();
        entry.insert("name".into(), json!(name));
        if host != LOCAL {
            entry.insert("host".into(), json!(self.host_key(host)));
        }
        entry.insert("path".into(), json!(folder));
        let mut list = self.written_projects();
        list.push(Value::Object(entry));
        self.edit_settings(vec![Edit::set(&["projects"], list)], cx);
        Ok(())
    }

    /// "Add folder to project…": another folder of the project at `index` of
    /// `projects`, at the end of its `worktrees`.
    pub fn add_project_folder(&mut self, index: usize, folder: &str, cx: &mut Context<Self>) -> Result<(), Refused> {
        let Some(host) = self.projects().into_iter().find(|p| p.index == index).map(|p| p.host) else {
            return Ok(());
        };
        let folder = self.check_folder(host, folder)?;
        let mut list = self.written_projects();
        let Some(Value::Object(entry)) = list.get_mut(index) else { return Ok(()) };
        let worktrees = entry.entry("worktrees").or_insert_with(|| json!([]));
        match worktrees.as_array_mut() {
            Some(worktrees) => worktrees.push(json!(folder)),
            None => *worktrees = json!([folder]),
        }
        self.edit_settings(vec![Edit::set(&["projects"], list)], cx);
        Ok(())
    }

    /// The conversations the list offers under the folder at `index` of
    /// `all` (S13): of its host, filed by the rule the sessions are filed
    /// by, [`projects::folder_of`] — the deepest folder holding it, unless
    /// the conversation is in another repository nested inside that folder
    /// (D441); else the folder whose own is its repository's root (D446) —
    /// newest first.
    pub fn conversations_of<'a>(&'a self, all: &[ListFolder], index: usize) -> Vec<&'a Conversation> {
        let folder = &all[index];
        let Some(conversations) = self.conversations.by_host.get(&folder.host) else { return Vec::new() };
        let folders: Vec<Folders<HostId>> =
            all.iter().map(|f| Folders { host: f.host, folders: f.folders.clone() }).collect();
        conversations
            .iter()
            .filter(|c| !self.conversations.deleted(folder.host, &c.id))
            .filter(|c| {
                let repo = c.repo.as_ref().map(|repo| (repo.root.as_path(), repo.worktree.as_path()));
                projects::folder_of(&folders, &folder.host, c.cwd.as_path(), repo).map(|(i, _)| i) == Some(index)
            })
            .collect()
    }

    /// Ask the daemons of `only`, or of every host, which conversations
    /// ran under the folders of the list (S13) — again with `again`, else
    /// only when the folders changed. A host with no folder is asked
    /// nothing and keeps nothing.
    pub(in crate::gui) fn ask_conversations(&mut self, only: Option<HostId>, again: bool, _: &mut Context<Self>) {
        let shown = self.list_folders();
        let hosts: Vec<HostId> = match only {
            Some(host) => vec![host],
            None => self.hosts(),
        };
        for host in hosts {
            // A pattern names folders that may not exist yet; the folder it
            // starts in is enough to ask about.
            let mut folders: Vec<String> = shown
                .iter()
                .filter(|p| p.host == host)
                .flat_map(|p| p.folders.iter())
                .map(|f| f.strip_suffix('*').map_or(f.as_str(), |p| p.rsplit_once('/').map_or(p, |(dir, _)| dir)))
                .filter(|f| f.starts_with('/'))
                .map(str::to_string)
                .collect();
            folders.sort();
            folders.dedup();
            if folders.is_empty() || !self.connected_to(host) {
                self.conversations.by_host.remove(&host);
                self.conversations.asked.remove(&host);
                continue;
            }
            if !again && self.conversations.asked.get(&host) == Some(&folders) {
                continue;
            }
            self.conversations.asked.insert(host, folders.clone());
            let call = Call::Conversations { folders: folders.into_iter().map(WirePath::new).collect(), limit: ASKED };
            self.request(host, call, move |shell, result, cx| {
                // A daemon of another build may not know the call: the list
                // goes on without them.
                if let CallResult::Conversations { conversations } = result {
                    shell.conversations.by_host.insert(host, conversations);
                    cx.notify();
                }
            });
        }
    }

    /// What the host of `folder` listed of its repository's worktrees.
    pub fn listed_worktrees(&self, folder: &ListFolder) -> Option<&RepoWorktrees> {
        let root = folder.root.as_deref()?;
        self.worktrees.by_host.get(&folder.host)?.iter().find(|repo| repo.folder.as_path() == root)
    }

    /// The lines of `folder`'s worktrees, a tool's own too with `all`
    /// (D332).
    pub fn worktree_lines_of(&self, folder: &ListFolder, all: bool) -> Vec<WorktreeLine> {
        worktree_lines(folder, self.listed_worktrees(folder), self.home_of(folder.host), all)
    }

    /// A window came back to the person: a worktree made or removed
    /// meanwhile by hand or by a tool shows (D332).
    pub(in crate::gui) fn worktrees_on_return(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if self.worktrees.returned.is_some_and(|at| now - at < RETURN_EVERY) {
            return;
        }
        self.worktrees.returned = Some(now);
        self.ask_worktrees(None, true, cx);
    }

    /// Ask the daemons of `only`, or of every host, for the worktrees of
    /// the list's folders (D332) — again with `again`, else only when the
    /// folders or the worktrees its sessions are in changed.
    pub(in crate::gui) fn ask_worktrees(&mut self, only: Option<HostId>, again: bool, _: &mut Context<Self>) {
        let shown = self.list_folders();
        let hosts: Vec<HostId> = match only {
            Some(host) => vec![host],
            None => self.hosts(),
        };
        for host in hosts {
            let mut folders: Vec<String> = shown
                .iter()
                .filter(|folder| folder.host == host)
                .filter_map(|folder| folder.root.as_ref())
                .map(|root| root.display().to_string())
                .collect();
            folders.sort();
            folders.dedup();
            if folders.is_empty() || !self.connected_to(host) {
                self.worktrees.forget(host);
                self.facts.forget(host);
                continue;
            }
            let mut working: Vec<String> = self
                .sessions_of(host)
                .iter()
                .filter_map(|info| info.repo.as_ref())
                .map(|repo| repo.worktree.display())
                .collect();
            working.sort();
            working.dedup();
            let key: Vec<String> = folders.iter().cloned().chain(working).collect();
            if !again && self.worktrees.asked.get(&host) == Some(&key) {
                continue;
            }
            self.worktrees.asked.insert(host, key);
            let call = Call::Worktrees { folders: folders.into_iter().map(WirePath::new).collect() };
            self.request(host, call, move |shell, result, cx| {
                if let CallResult::Worktrees { repos } = result {
                    // The heads' "N old" (D352): asked with the list when
                    // what is known of a repository has aged.
                    let roots = repos.iter().map(|repo| repo.folder.as_path().to_path_buf()).collect();
                    shell.worktrees.by_host.insert(host, repos);
                    shell.facts_ahead(host, roots, cx);
                    cx.notify();
                }
            });
        }
    }

    /// A conversation resumed (S13): a new terminal on `host` in its folder,
    /// with `claude --resume` typed into its shell — the shell the person's
    /// own terminals have, so `PATH`, the agent's hooks and the shell after
    /// the agent ends are as ever.
    pub fn resume(&mut self, host: HostId, conversation: &Conversation, place: Place, _: &mut Context<Self>) {
        let Some(line) = resume_line(conversation, self.agent_command().as_deref()) else { return };
        if !self.connected_to(host) {
            return;
        }
        let place = self.spawn_place(place);
        let cwd = conversation.cwd.clone();
        let request = Spawn { cwd, program: None, args: Vec::new(), cols: 80, rows: 24, name: None };
        self.request(host, Call::Spawn(request), move |shell, result, cx| match result {
            CallResult::Spawned { session } => {
                let (id, incarnation) = (session.id, session.incarnation);
                // Typed before the shell has drawn its prompt: the terminal
                // holds it, as it holds what a person types that early.
                if let Some(client) = shell.link(host).driver.client().get() {
                    client.input(id, incarnation, InputEvent::Text { text: line.clone() });
                }
                shell.show_spawned(host, session, place, cx);
            }
            CallResult::Error(error) => shell.fail(host, &error, cx),
            _ => {}
        });
    }

    /// "Remove project": the entry at `index` of `projects` out of the file
    /// — if it is still the one with `path`: the file may have changed
    /// since the menu named it. Its sessions run on, under "Other".
    pub fn remove_project(&mut self, index: usize, path: &str, cx: &mut Context<Self>) {
        let mut list = self.written_projects();
        if list.get(index).and_then(|entry| entry.get("path")).and_then(Value::as_str) != Some(path) {
            return;
        }
        list.remove(index);
        self.edit_settings(vec![Edit::set(&["projects"], list)], cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(path: &str, branch: &str) -> Worktree {
        Worktree { path: WirePath::from(path), branch: Some(branch.into()), locked: false, prunable: false }
    }

    /// The folder of `/g/app` with a row in each of `rows`' worktrees.
    fn app(rows: &[Option<&str>]) -> ListFolder {
        ListFolder {
            kind: Kind::Repo(LOCAL, PathBuf::from("/g/app")),
            host: LOCAL,
            name: "app".into(),
            root: Some(PathBuf::from("/g/app")),
            folders: vec!["/g/app".into()],
            icon: DEFAULT_ICON.into(),
            color: 0,
            project: None,
            rows: rows
                .iter()
                .enumerate()
                .map(|(i, w)| Filed { index: i, key: Key::new(LOCAL, i as u64 + 1), worktree: w.map(PathBuf::from) })
                .collect(),
        }
    }

    /// D332: the worktrees sessions work in first, as the rows are, then
    /// every other one git lists — not the main checkout, not a tool's own
    /// unless asked for, nor one whose folder is gone.
    #[test]
    fn every_worktree_has_a_line_and_a_tool_s_own_only_when_asked() {
        let listed = RepoWorktrees {
            folder: WirePath::from("/g/app"),
            repo: WirePath::from("/g/app"),
            worktrees: vec![
                worktree("/g/app", "main"),
                worktree("/g/app-zed", "zed"),
                worktree("/g/app-fix", "fix"),
                worktree("/g/app/.claude/worktrees/wf_1", "wf_1"),
                worktree("/home/u/worktrees/app/839e", "neuro"),
                Worktree { locked: true, ..worktree("/g/app-locked", "locked") },
                Worktree { prunable: true, ..worktree("/tmp/gone", "gone") },
                worktree("/g/app-buildcheck", "buildcheck"),
            ],
        };
        let home = Path::new("/home/u");
        let folder = app(&[None, Some("/g/app-fix"), Some("/g/app-fix"), Some("/g/app/.claude/worktrees/wf_1")]);
        let lines = worktree_lines(&folder, Some(&listed), Some(home), false);
        let shape: Vec<(&str, Option<&str>, usize)> =
            lines.iter().map(|l| (l.path.to_str().unwrap(), l.branch.as_deref(), l.sessions)).collect();
        assert_eq!(
            shape,
            [
                ("/g/app-fix", Some("fix"), 2),
                ("/g/app/.claude/worktrees/wf_1", Some("wf_1"), 1),
                ("/g/app-buildcheck", Some("buildcheck"), 0),
                ("/g/app-zed", Some("zed"), 0),
            ],
            "Claude Code's shows while a session works in it"
        );
        let all = worktree_lines(&folder, Some(&listed), Some(home), true);
        let paths: Vec<&str> = all.iter().map(|l| l.path.to_str().unwrap()).collect();
        assert_eq!(
            paths,
            [
                "/g/app-fix",
                "/g/app/.claude/worktrees/wf_1",
                "/g/app-buildcheck",
                "/g/app-locked",
                "/g/app-zed",
                "/home/u/worktrees/app/839e",
                "/tmp/gone"
            ],
            "with all, the tools' too"
        );
        let unlisted = worktree_lines(&folder, None, Some(home), false);
        assert_eq!(unlisted.len(), 2, "before the host answers, the lines sessions are in");
        assert_eq!(unlisted[0].branch, None, "named by the session's repository then");
    }

    #[test]
    fn a_folder_is_taken_from_the_home_of_its_own_host() {
        let home = Path::new("/home/fleffy");
        assert_eq!(expand("~/Git/app", Some(home)), "/home/fleffy/Git/app");
        assert_eq!(expand("~", Some(home)), "/home/fleffy");
        assert_eq!(expand("~other/app", Some(home)), "~other/app", "another person's home is not ours to guess");
        assert_eq!(expand("~/Git/app", None), "~/Git/app", "a host not heard from yet");
        assert_eq!(expand("/srv/app", Some(home)), "/srv/app");
    }

    #[test]
    fn a_typed_folder_is_absolute_and_loses_its_last_slash() {
        assert_eq!(written_folder(" /srv/app/ ").as_deref(), Some("/srv/app"));
        assert_eq!(written_folder("~/Git/app").as_deref(), Some("~/Git/app"));
        assert_eq!(written_folder("/").as_deref(), Some("/"));
        assert_eq!(written_folder("Git/app"), None);
        assert_eq!(written_folder(""), None);
        assert_eq!(folder_name("/home/me/Git/golove-frontend"), "golove-frontend");
        assert_eq!(folder_name("~/src/app-*"), "app-");
    }

    #[test]
    fn a_conversation_is_resumed_by_a_line_typed_into_the_shell() {
        let mut conversation = Conversation {
            agent: "claude".into(),
            id: "5cbc7d5f-9fe5-46b1-97dc-bffe22cce137".into(),
            cwd: WirePath::from("/home/me/app"),
            title: "Fix the tests".into(),
            modified: 0,
            config_dir: None,
            repo: None,
        };
        let line = |conversation: &Conversation| resume_line(conversation, Some("claude"));
        assert_eq!(line(&conversation).unwrap(), "claude --resume 5cbc7d5f-9fe5-46b1-97dc-bffe22cce137\r");
        let flags = Some("claude --dangerously-skip-permissions");
        assert_eq!(
            resume_line(&conversation, flags).unwrap(),
            "claude --dangerously-skip-permissions --resume 5cbc7d5f-9fe5-46b1-97dc-bffe22cce137\r",
            "the person's agent command, flags and all (D318)"
        );
        assert_eq!(
            resume_line(&conversation, Some("codex")).unwrap(),
            "claude --resume 5cbc7d5f-9fe5-46b1-97dc-bffe22cce137\r",
            "a Claude Code conversation is resumed by Claude Code"
        );
        conversation.config_dir = Some(WirePath::from("/home/me/.claude-secondary"));
        assert_eq!(
            line(&conversation).unwrap(),
            "CLAUDE_CONFIG_DIR='/home/me/.claude-secondary' claude --resume 5cbc7d5f-9fe5-46b1-97dc-bffe22cce137\r",
            "another account's conversation, with its configuration"
        );
        conversation.id = "x; rm -rf ~".into();
        assert_eq!(line(&conversation), None, "a file name is not a command");
    }
}
