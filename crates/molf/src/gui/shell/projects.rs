//! The projects of `settings.json` against the window's hosts (S12, D287):
//! which of them the list shows, the list in its groups, and the edits that
//! add a project, a folder of one, or take one out. An edit writes the
//! whole list back, as `hosts` is written; the entries go back as they
//! were read, so a field this build does not know survives a click.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use gpui_kit::Context;
use molf_core::projects::{self, Folders, Group, Row};
use molf_layout::Place;
use molf_proto::{Call, CallResult, Conversation, InputEvent, Spawn, WirePath};
use molf_settings::Edit;
use serde_json::{Map, Value, json};

use crate::gui::{
    shell::Shell,
    table::{HostId, Key, LOCAL},
};

/// How many conversations a daemon is asked for per folder (S13); the
/// list shows `sidebar.conversations` of them per project.
const ASKED: u16 = 8;

/// The past conversations of each host under its projects' folders, as its
/// daemon last said (S13).
#[derive(Default)]
pub(in crate::gui) struct Conversations {
    by_host: HashMap<HostId, Vec<Conversation>>,
    /// The folders last asked about, per host: a change of the settings
    /// that leaves them as they were — the zoom, the theme — asks nothing.
    asked: HashMap<HostId, Vec<String>>,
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

/// What is typed to resume `conversation`, Enter and all; `None` for an id
/// that is not one Claude Code makes — it is a file name on the host, and
/// goes into a shell.
fn resume_line(conversation: &Conversation) -> Option<String> {
    let id = &conversation.id;
    let plain = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !plain || conversation.agent != "claude" {
        return None;
    }
    let config = match &conversation.config_dir {
        Some(dir) => format!("CLAUDE_CONFIG_DIR='{}' ", dir.display().replace('\'', r"'\''")),
        None => String::new(),
    };
    Some(format!("{config}claude --resume {id}\r"))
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

    /// The list in its groups (S12): the pinned rows, a group per project
    /// of `shown`, then the rest — each in the person's order.
    pub fn list_groups(&self, shown: &[Shown]) -> Vec<Group<Key>> {
        let folders: Vec<Folders<HostId>> =
            shown.iter().map(|project| Folders { host: project.host, folders: project.folders.clone() }).collect();
        let rows = self.sessions().into_iter().map(|(key, info)| Row {
            key,
            host: key.host,
            cwd: info.cwd.as_path(),
            pinned: info.pinned,
        });
        projects::groups(rows, &folders)
    }

    /// Every row in the order the list shows them, folded groups too: the
    /// rows `ctrl-1..5` count (D109).
    pub fn listed(&self) -> Vec<Key> {
        self.list_groups(&self.projects()).into_iter().flat_map(|group| group.rows).map(|(_, key)| key).collect()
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

    /// The conversations the list offers under `project` (S13): of its host,
    /// filed under it by the rule the sessions are filed by, newest first.
    pub fn conversations_of(&self, project: &Shown, shown: &[Shown]) -> Vec<&Conversation> {
        let Some(all) = self.conversations.by_host.get(&project.host) else { return Vec::new() };
        let Some(own) = shown.iter().position(|p| p.index == project.index) else { return Vec::new() };
        let folders: Vec<Folders<HostId>> =
            shown.iter().map(|p| Folders { host: p.host, folders: p.folders.clone() }).collect();
        all.iter().filter(|c| projects::project_of(&folders, &project.host, c.cwd.as_path()) == Some(own)).collect()
    }

    /// Ask the daemons of `only`, or of every host, which conversations
    /// ran under their projects' folders (S13) — again with `again`, else
    /// only when the folders changed. A host without projects is asked
    /// nothing and keeps nothing.
    pub(in crate::gui) fn ask_conversations(&mut self, only: Option<HostId>, again: bool, _: &mut Context<Self>) {
        let shown = self.projects();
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

    /// A conversation resumed (S13): a new terminal on `host` in its folder,
    /// with `claude --resume` typed into its shell — the shell the person's
    /// own terminals have, so `PATH`, the agent's hooks and the shell after
    /// the agent ends are as ever.
    pub fn resume(&mut self, host: HostId, conversation: &Conversation, place: Place, _: &mut Context<Self>) {
        let Some(line) = resume_line(conversation) else { return };
        if !self.connected_to(host) {
            return;
        }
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
        };
        assert_eq!(resume_line(&conversation).unwrap(), "claude --resume 5cbc7d5f-9fe5-46b1-97dc-bffe22cce137\r");
        conversation.config_dir = Some(WirePath::from("/home/me/.claude-secondary"));
        assert_eq!(
            resume_line(&conversation).unwrap(),
            "CLAUDE_CONFIG_DIR='/home/me/.claude-secondary' claude --resume 5cbc7d5f-9fe5-46b1-97dc-bffe22cce137\r",
            "another account's conversation, with its configuration"
        );
        conversation.id = "x; rm -rf ~".into();
        assert_eq!(resume_line(&conversation), None, "a file name is not a command");
    }
}
