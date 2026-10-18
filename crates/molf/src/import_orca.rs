//! `molf --import-orca` (spec/sessions.md S12, D290, D394): the repositories
//! Orca knows, as projects of `settings.json` — each on its host, with its
//! name, its colour and its mark. Run once by a person moving over; run
//! again it adds what is new and follows what Orca changed, never what the
//! person changed here since. Not their worktrees: the host's git lists
//! those (D332), and Orca's list keeps every scratch checkout a tool ever
//! made under `/tmp` (D394).
//!
//! Orca keeps its state in SQLite, one JSON document per domain
//! (`profile_state_documents(domain, payload)`). It is read through the
//! system's `sqlite3 -json` — present on macOS — rather than a SQLite crate
//! linked into the window for one command; without it, an older Orca's
//! `orca-data.json` holds the same documents.
//!
//! What Orca says of a repository, and where:
//!
//! - `repos`: this machine's repositories — `id`, `path`, `displayName`,
//!   `badgeColor`, `repoIcon` (`{type: "lucide", name: "Sparkles"}`, or
//!   `{type: "image", src: "https://www.google.com/s2/favicons?domain=…"}`);
//! - `projects`: colour and icon again, for `repo:<id>`, of any host;
//! - `projectHostSetups`: a repository's folder on a host;
//! - worktrees, as `<repo id>::<folder>` under a host: `worktreeMeta`,
//!   `workspaceSessionsByHostId` (`tabsByWorktree`,
//!   `lastVisitedAtByWorktreeId`), `remoteLayoutSnapshots`;
//! - `ui.manualRepoOrder`: the order of the sidebar.
//!
//! A host is `local`, `ssh:<target>` — `sshTargets` names its `configHost`
//! — or `runtime:<environment>`, an Orca server elsewhere, which
//! `orca-environments.json` names; that name is taken for the host's name
//! in `hosts`. This machine's Orca has seen only part of a server's: each
//! host of `hosts` is read too, over `ssh` (D394) — its Orca's own
//! repositories are that host's projects.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use molf_core::projects::Mark;
use molf_platform::{Dirs, Platform};
use molf_settings::{Edit, GuiSettings, Store};
use serde_json::{Map, Value, json};

use crate::t;

/// A repository of Orca's as a project.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// `None`: this machine.
    pub host: Option<String>,
    pub name: String,
    pub path: String,
    pub color: Option<String>,
    pub icon: Option<String>,
}

/// A folder Orca has that does not become a project.
#[derive(Debug, Clone, PartialEq)]
pub enum Left {
    /// A home folder would hold every session of its host.
    Home { host: Option<String>, path: String },
    /// A host Orca names by an id nothing here explains.
    UnknownHost { host: String, path: String },
}

/// What Orca's state says.
#[derive(Debug, Default, PartialEq)]
pub struct Reading {
    pub found: Vec<Found>,
    pub left: Vec<Left>,
}

impl Reading {
    /// `other` after what is here, a project already here by host and
    /// folder left out: the first reading of a project wins.
    fn extend(&mut self, other: Reading) {
        for found in other.found {
            if !self.found.iter().any(|f| f.host == found.host && f.path == found.path) {
                self.found.push(found);
            }
        }
        for left in other.left {
            if !self.left.contains(&left) {
                self.left.push(left);
            }
        }
    }

    /// What another host's Orca says, as seen from here: its own
    /// repositories are `host`'s. Its other hosts are other machines' ids
    /// for machines this one may know by other names, and are left out.
    fn of_host(self, host: &str) -> Reading {
        let found = self
            .found
            .into_iter()
            .filter(|found| found.host.is_none())
            .map(|found| Found { host: Some(host.to_string()), ..found })
            .collect();
        let left = self
            .left
            .into_iter()
            .filter_map(|left| match left {
                Left::Home { host: None, path } => Some(Left::Home { host: Some(host.to_string()), path }),
                _ => None,
            })
            .collect();
        Reading { found, left }
    }
}

/// One repository on one host, as the documents tell it piece by piece.
#[derive(Default)]
struct Repo {
    main: Option<String>,
    paths: Vec<String>,
    name: Option<String>,
    color: Option<String>,
    icon: Option<String>,
}

impl Repo {
    fn add(&mut self, path: &str) {
        let path = path.trim_end_matches('/');
        if path.starts_with('/') && !self.paths.iter().any(|p| p == path) {
            self.paths.push(path.to_string());
        }
    }
}

/// `Sparkles` → `sparkles`, `WandSparkles` → `wand-sparkles`, `Code2` →
/// `code-2`: Lucide's component name as its file is named.
fn lucide_name(component: &str) -> String {
    let mut name = String::new();
    let mut previous: Option<char> = None;
    for c in component.chars() {
        let boundary = match previous {
            Some(p) => {
                (c.is_ascii_uppercase() && !p.is_ascii_uppercase()) || (c.is_ascii_digit() && !p.is_ascii_digit())
            }
            None => false,
        };
        if boundary && !name.ends_with('-') {
            name.push('-');
        }
        name.push(c.to_ascii_lowercase());
        previous = Some(c);
    }
    name
}

/// A `repoIcon` as a mark of `projects[].icon`: a Lucide component by its
/// file's name, an image — Orca's favicons are Google's service asked about
/// a domain — as `favicon:<domain>` or `url:<address>` (D393).
fn icon_of(value: Option<&Value>) -> Option<String> {
    let icon = value?;
    match icon.get("type")?.as_str()? {
        "lucide" => Some(lucide_name(icon.get("name")?.as_str()?)),
        "image" => Mark::of_image(icon.get("src")?.as_str()?).map(|mark| mark.setting()),
        _ => None,
    }
}

fn color_of(value: Option<&Value>) -> Option<String> {
    let color = value?.as_str()?;
    let hex = color.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| color.to_ascii_lowercase())
}

/// `<repo id>::<folder>`, with the host's prefix of the last-visited keys
/// (`<host>|`) taken off.
fn worktree_key(key: &str) -> Option<(&str, &str)> {
    let key = key.rsplit_once('|').map_or(key, |(_, rest)| rest);
    key.split_once("::")
}

/// A home folder: `/home/<name>`, `/Users/<name>`, `/root`.
fn is_home(path: &str) -> bool {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    matches!(parts.as_slice(), ["root"] | ["home" | "Users", _])
}

/// What a project is called when nobody named it: its folder's last part.
fn folder_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// The projects in Orca's `state` (domain → document) and
/// `orca-environments.json` (`environments`), in Orca's order.
pub fn read(state: &Map<String, Value>, environments: &Value) -> Reading {
    let mut repos: HashMap<(String, String), Repo> = HashMap::new();
    let mut seen: Vec<(String, String)> = Vec::new();
    // The repository `id` of `host`, met now or before; in the order met.
    fn met<'a>(
        repos: &'a mut HashMap<(String, String), Repo>,
        seen: &mut Vec<(String, String)>,
        host: &str,
        id: &str,
    ) -> &'a mut Repo {
        let key = (host.to_string(), id.to_string());
        if !seen.contains(&key) {
            seen.push(key.clone());
        }
        repos.entry(key).or_default()
    }
    let list = |domain: &str| state.get(domain).and_then(Value::as_array).cloned().unwrap_or_default();
    let object = |domain: &str| state.get(domain).and_then(Value::as_object).cloned().unwrap_or_default();
    let text = |value: &Value, field: &str| value.get(field).and_then(Value::as_str).map(str::to_string);

    for entry in list("repos") {
        let (Some(id), Some(path)) = (text(&entry, "id"), text(&entry, "path")) else { continue };
        let repo = met(&mut repos, &mut seen, "local", &id);
        repo.add(&path);
        repo.main = Some(path.trim_end_matches('/').to_string());
        repo.name = text(&entry, "displayName").filter(|n| !n.is_empty());
        repo.color = color_of(entry.get("badgeColor"));
        repo.icon = icon_of(entry.get("repoIcon"));
    }
    for entry in list("projectHostSetups") {
        let (Some(host), Some(id), Some(path)) = (text(&entry, "hostId"), text(&entry, "repoId"), text(&entry, "path"))
        else {
            continue;
        };
        let repo = met(&mut repos, &mut seen, &host, &id);
        repo.add(&path);
        repo.main.get_or_insert_with(|| path.trim_end_matches('/').to_string());
        if repo.name.is_none() {
            repo.name = text(&entry, "displayName").filter(|n| !n.is_empty());
        }
    }
    for (key, meta) in object("worktreeMeta") {
        let Some((id, path)) = worktree_key(&key) else { continue };
        let host = meta.get("hostId").and_then(Value::as_str).unwrap_or("local");
        met(&mut repos, &mut seen, host, id).add(path);
    }
    for (host, session) in object("workspaceSessionsByHostId") {
        for field in ["tabsByWorktree", "lastVisitedAtByWorktreeId"] {
            for key in session.get(field).and_then(Value::as_object).into_iter().flat_map(|o| o.keys()) {
                if let Some((id, path)) = worktree_key(key) {
                    met(&mut repos, &mut seen, &host, id).add(path);
                }
            }
        }
    }
    for (environment, snapshot) in object("remoteLayoutSnapshots") {
        let host = format!("runtime:{environment}");
        for key in snapshot.get("workspaces").and_then(Value::as_object).into_iter().flat_map(|o| o.keys()) {
            if let Some((id, path)) = worktree_key(key) {
                met(&mut repos, &mut seen, &host, id).add(path);
            }
        }
    }
    // A project's colour and icon are its repositories', on every host.
    for entry in list("projects") {
        let sources: Vec<String> = entry
            .get("sourceRepoIds")
            .and_then(Value::as_array)
            .map(|ids| ids.iter().filter_map(|id| id.as_str().map(str::to_string)).collect())
            .unwrap_or_else(|| {
                text(&entry, "id").and_then(|id| id.strip_prefix("repo:").map(str::to_string)).into_iter().collect()
            });
        for (_, repo) in repos.iter_mut().filter(|((_, id), _)| sources.contains(id)) {
            repo.color = repo.color.take().or_else(|| color_of(entry.get("badgeColor")));
            repo.icon = repo.icon.take().or_else(|| icon_of(entry.get("repoIcon")));
            if repo.name.is_none() {
                repo.name = text(&entry, "displayName").filter(|n| !n.is_empty());
            }
        }
    }

    // Orca's sidebar order first, then the rest as they were met.
    let order: Vec<(String, String)> = state
        .get("ui")
        .and_then(|ui| ui.get("manualRepoOrder"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some((text(entry, "hostId")?, text(entry, "repoId")?)))
        .collect();
    let mut keys: Vec<(String, String)> = order.into_iter().filter(|key| repos.contains_key(key)).collect();
    keys.extend(seen.into_iter().filter(|key| !keys.contains(key)).collect::<Vec<_>>());

    let mut reading = Reading::default();
    for key in keys {
        let Some(mut repo) = repos.remove(&key) else { continue };
        if repo.paths.is_empty() {
            continue;
        }
        // The folder whose name the others extend is the repository's own:
        // `app` beside `app-fix`. Shortest stands in when nothing says.
        let main =
            repo.main.take().unwrap_or_else(|| repo.paths.iter().min_by_key(|p| p.len()).cloned().unwrap_or_default());
        let host = match key.0.as_str() {
            "local" => None,
            other => match host_name(other, state, environments) {
                Some(name) => Some(name),
                None => {
                    reading.left.push(Left::UnknownHost { host: other.to_string(), path: main });
                    continue;
                }
            },
        };
        if is_home(&main) {
            reading.left.push(Left::Home { host, path: main });
            continue;
        }
        let name = repo.name.unwrap_or_else(|| folder_name(&main).to_string());
        reading.found.push(Found { host, name, path: main, color: repo.color, icon: repo.icon });
    }
    reading
}

/// The name a host of Orca's is known by: its `ssh` alias, or the name of
/// its Orca server.
fn host_name(host: &str, state: &Map<String, Value>, environments: &Value) -> Option<String> {
    let named = |entries: Option<&Value>, id: &str, fields: &[&str]| {
        entries?.as_array()?.iter().find(|e| e.get("id").and_then(Value::as_str) == Some(id)).and_then(|e| {
            fields.iter().find_map(|f| e.get(*f).and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_string))
        })
    };
    if let Some(id) = host.strip_prefix("runtime:") {
        return named(environments.get("environments"), id, &["name"]);
    }
    if let Some(id) = host.strip_prefix("ssh:") {
        return named(state.get("sshTargets"), id, &["configHost", "label", "host"]);
    }
    None
}

/// What the import last left in a project's name, colour and mark, where
/// that was Orca's (D394): kept in the state folder, `orca-import.json`, so
/// a later run tells what the person changed since from what Orca did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Record {
    by_project: HashMap<(Option<String>, String), Fields>,
}

/// A project's name, colour and mark as Orca gave them; `None` where the
/// project holds something else, which is the person's.
#[derive(Debug, Default, Clone, PartialEq)]
struct Fields {
    name: Option<String>,
    color: Option<String>,
    icon: Option<String>,
}

const RECORD_FILE: &str = "orca-import.json";

impl Record {
    fn from_json(value: &Value) -> Record {
        let mut by_project = HashMap::new();
        for entry in value.get("projects").and_then(Value::as_array).into_iter().flatten() {
            let text = |field: &str| entry.get(field).and_then(Value::as_str).map(str::to_string);
            let Some(path) = text("path") else { continue };
            let fields = Fields { name: text("name"), color: text("color"), icon: text("icon") };
            by_project.insert((text("host"), path), fields);
        }
        Record { by_project }
    }

    fn to_json(&self) -> Value {
        let mut keys: Vec<&(Option<String>, String)> = self.by_project.keys().collect();
        keys.sort();
        let projects: Vec<Value> = keys
            .into_iter()
            .map(|key| {
                let fields = &self.by_project[key];
                let mut entry = Map::new();
                if let Some(host) = &key.0 {
                    entry.insert("host".into(), json!(host));
                }
                entry.insert("path".into(), json!(key.1));
                for (field, value) in [("name", &fields.name), ("color", &fields.color), ("icon", &fields.icon)] {
                    if let Some(value) = value {
                        entry.insert(field.into(), json!(value));
                    }
                }
                Value::Object(entry)
            })
            .collect();
        json!({ "version": 1, "projects": projects })
    }

    /// The record in `state`; an empty one when there is none or it cannot
    /// be read — as on the first run.
    fn load(state: &Path) -> Record {
        std::fs::read(state.join(RECORD_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .map(|value| Record::from_json(&value))
            .unwrap_or_default()
    }

    /// Into `state`, through a file beside it: a run cut short leaves the
    /// last record whole.
    fn save(&self, state: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(state)?;
        let part = state.join(format!("{RECORD_FILE}.part"));
        let text = serde_json::to_string_pretty(&self.to_json()).map_err(std::io::Error::other)?;
        std::fs::write(&part, text + "\n")?;
        std::fs::rename(part, state.join(RECORD_FILE))
    }
}

/// What one project of Orca's did to the file.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Added(Found),
    /// A project that was there, brought in line with Orca: the name,
    /// colour and mark Orca has that the person did not change here.
    Changed {
        name: String,
        renamed_from: Option<String>,
        color: Option<String>,
        icon: Option<String>,
    },
    Kept {
        name: String,
    },
}

impl Fields {
    fn get(&self, field: &str) -> Option<&str> {
        match field {
            "name" => self.name.as_deref(),
            "color" => self.color.as_deref(),
            _ => self.icon.as_deref(),
        }
    }
}

/// Whether a field of a project already in the file takes Orca's value
/// (D394): where it says nothing; where it still holds what the import left
/// there last time (`recorded`, of a run that recorded the project); and,
/// with nothing recorded — the first run — where `first` says the value is
/// no choice of the person's. Otherwise what the file says is theirs.
fn takes(current: Option<&str>, orca: &str, recorded: Option<Option<&str>>, first: bool) -> bool {
    let Some(current) = current else { return true };
    if current == orca {
        return false;
    }
    match recorded {
        Some(recorded) => recorded == Some(current),
        None => first,
    }
}

/// `found` into the entries of `projects` as the file has them, against
/// what the import left last time (`record`): a project already there by
/// host and folder — or holding the folder as a worktree — gets Orca's
/// name, colour and mark where [`takes`] says;
/// the rest go at the end. Gives the list, what happened to each, and the
/// record for next time. Run twice, the second run changes nothing.
pub fn merge(existing: &[Value], found: &[Found], record: &Record) -> (Vec<Value>, Vec<Outcome>, Record) {
    let mut list = existing.to_vec();
    let mut outcomes = Vec::new();
    let mut next = record.clone();
    let host_of = |entry: &Value| entry.get("host").and_then(Value::as_str).map(str::to_string);
    let folders_of = |entry: &Value| -> Vec<String> {
        let path = entry.get("path").and_then(Value::as_str).map(|p| p.trim_end_matches('/').to_string());
        let worktrees = entry.get("worktrees").and_then(Value::as_array).into_iter().flatten();
        path.into_iter()
            .chain(worktrees.filter_map(|w| w.as_str()).map(|w| w.trim_end_matches('/').to_string()))
            .collect()
    };
    for project in found {
        let key = (project.host.clone(), project.path.clone());
        let at =
            list.iter().position(|entry| host_of(entry) == project.host && folders_of(entry).contains(&project.path));
        let Some(at) = at else {
            let mut entry = Map::new();
            entry.insert("name".into(), json!(project.name));
            if let Some(host) = &project.host {
                entry.insert("host".into(), json!(host));
            }
            entry.insert("path".into(), json!(project.path));
            if let Some(color) = &project.color {
                entry.insert("color".into(), json!(color));
            }
            if let Some(icon) = &project.icon {
                entry.insert("icon".into(), json!(icon));
            }
            list.push(Value::Object(entry));
            let fields =
                Fields { name: Some(project.name.clone()), color: project.color.clone(), icon: project.icon.clone() };
            next.by_project.insert(key, fields);
            outcomes.push(Outcome::Added(project.clone()));
            continue;
        };
        let Some(entry) = list[at].as_object_mut() else { continue };
        // Folded under another project's folder, it is that project: only
        // a project named by this folder is Orca's to restyle.
        let own = entry.get("path").and_then(Value::as_str).map(|p| p.trim_end_matches('/')) == Some(&project.path);
        let prior = record.by_project.get(&key);
        let current =
            |entry: &Map<String, Value>, field: &str| entry.get(field).and_then(Value::as_str).map(str::to_string);
        let take = |entry: &Map<String, Value>, field: &str, orca: Option<&str>, first: bool| -> Option<String> {
            let orca = orca.filter(|_| own)?;
            let recorded = prior.map(|prior| prior.get(field));
            takes(current(entry, field).as_deref(), orca, recorded, first).then(|| orca.to_string())
        };
        let is_image = |icon: Option<&str>| icon.and_then(Mark::parse).and_then(|mark| mark.image()).is_some();
        let old_name = current(entry, "name");
        // First run: a name that is merely the folder's was nobody's
        // choice; nor a mark standing in for Orca's image, which flof could
        // not show before (D393) — and its colour went with it.
        let plain_name = old_name.as_deref() == Some(folder_name(&project.path));
        let old_icon = current(entry, "icon");
        let stand_in = is_image(project.icon.as_deref()) && old_icon.is_some() && !is_image(old_icon.as_deref());
        let renamed = take(entry, "name", Some(&project.name), plain_name);
        let icon = take(entry, "icon", project.icon.as_deref(), stand_in);
        let color = take(entry, "color", project.color.as_deref(), stand_in && icon.is_some());
        for (field, value) in [("name", &renamed), ("color", &color), ("icon", &icon)] {
            if let Some(value) = value {
                entry.insert(field.into(), json!(value));
            }
        }
        if own {
            // What holds Orca's value now is recorded as such; what holds
            // the person's keeps what was recorded before, or nothing.
            let holds = |field: &str, orca: &Option<String>| -> Option<String> {
                match (current(entry, field), orca) {
                    (Some(now), Some(orca)) if &now == orca => Some(now),
                    _ => prior.and_then(|prior| prior.get(field).map(str::to_string)),
                }
            };
            let fields = Fields {
                name: holds("name", &Some(project.name.clone())),
                color: holds("color", &project.color),
                icon: holds("icon", &project.icon),
            };
            next.by_project.insert(key, fields);
        }
        let name = current(entry, "name").unwrap_or_else(|| project.name.clone());
        let renamed_from = renamed.and(old_name);
        outcomes.push(if renamed_from.is_none() && color.is_none() && icon.is_none() {
            Outcome::Kept { name }
        } else {
            Outcome::Changed { name, renamed_from, color, icon }
        });
    }
    (list, outcomes, next)
}

/// Where Orca keeps its state on this system.
fn orca_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/orca")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map_or_else(|| home.join("AppData/Roaming"), PathBuf::from).join("orca")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from).join("orca")
    }
}

/// `path` as an SQLite URI: every byte but the plain ones and `/` escaped.
fn sqlite_uri(path: &Path) -> String {
    let mut uri = String::from("file:");
    for byte in path.to_string_lossy().bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri + "?immutable=1&mode=ro"
}

/// The rows of `profile_state_documents` as `domain → document`.
fn documents(rows: &[u8]) -> Result<Map<String, Value>, String> {
    let rows: Vec<Value> = serde_json::from_slice(rows).map_err(|e| e.to_string())?;
    let mut state = Map::new();
    for row in rows {
        let (Some(domain), Some(payload)) =
            (row.get("domain").and_then(Value::as_str), row.get("payload").and_then(Value::as_str))
        else {
            continue;
        };
        if let Ok(document) = serde_json::from_str(payload) {
            state.insert(domain.to_string(), document);
        }
    }
    Ok(state)
}

/// Whose files a profile's are: Orca's own, never written to, or a copy
/// of another host's that is ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Files {
    Orca,
    Copy,
}

/// One profile's documents: from its database through `sqlite3`, else
/// from `orca-data.json`.
///
/// The database is in WAL mode. While Orca runs, its `-shm` is there and a
/// read-only open sees the latest state, the WAL included. With Orca closed
/// the `-shm` is gone, and a read-only connection may not make one: the
/// open fails (`unable to open database file`). Then nothing is pending in
/// a WAL either, and the file is read as immutable — still without writing
/// a byte beside Orca's files. A copy is ours: opened as any database, the
/// WAL copied with it is replayed, which is where Orca's latest state is.
fn profile_state(profile: &Path, files: Files) -> Result<Map<String, Value>, String> {
    let database = profile.join("profile-state.db");
    if database.is_file() {
        let sqlite =
            ["/usr/bin/sqlite3", "sqlite3"].into_iter().find(|p| !p.starts_with('/') || Path::new(p).is_file());
        let query = "select domain, payload from profile_state_documents";
        let plain = database.to_string_lossy().into_owned();
        let opens: Vec<Vec<String>> = match files {
            Files::Orca => {
                vec![vec!["-readonly".into(), "-json".into(), plain], vec!["-json".into(), sqlite_uri(&database)]]
            }
            Files::Copy => vec![vec!["-json".into(), plain], vec!["-json".into(), sqlite_uri(&database)]],
        };
        for open in opens {
            match Command::new(sqlite.unwrap_or("sqlite3")).args(&open).arg(query).output() {
                Ok(output) if output.status.success() => return documents(&output.stdout),
                Ok(output) => {
                    tracing::debug!("sqlite3 refused Orca's state: {}", String::from_utf8_lossy(&output.stderr))
                }
                Err(error) => {
                    tracing::warn!("sqlite3 could not be run: {error}");
                    break;
                }
            }
        }
    }
    let data = std::fs::read(profile.join("orca-data.json")).map_err(|e| e.to_string())?;
    match serde_json::from_slice(&data).map_err(|e| e.to_string())? {
        Value::Object(state) => Ok(state),
        _ => Err("orca-data.json is not an object".into()),
    }
}

/// The profiles under `orca`, each a folder of `profiles`.
fn profiles_in(orca: &Path) -> Vec<PathBuf> {
    let mut profiles: Vec<PathBuf> = std::fs::read_dir(orca.join("profiles"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    profiles.sort();
    profiles
}

/// What runs on another host (D394): its Orca's profiles — the database,
/// its WAL, the older JSON — as a `tar` on standard output; nothing when it
/// has no Orca. Copied rather than read there: a host has `sh` and `tar`,
/// not always `sqlite3` (opolelink has none), and a read there could leave
/// a `-shm` beside Orca's files. Plain `sh`, no single quote inside, as the
/// window's own command to a host.
const REMOTE: &str = r#"sh -c 'for d in "${XDG_CONFIG_HOME:-$HOME/.config}/orca" "$HOME/Library/Application Support/orca"; do if [ -d "$d/profiles" ]; then cd "$d" || exit 1; set --; for f in profiles/*/profile-state.db profiles/*/profile-state.db-wal profiles/*/orca-data.json; do [ -f "$f" ] && set -- "$@" "$f"; done; [ $# -gt 0 ] && exec tar -cf - "$@"; exit 0; fi; done'"#;

/// A folder of this run's own, gone with it.
struct Scratch(PathBuf);

impl Scratch {
    fn new(host: &str) -> std::io::Result<Scratch> {
        let tag: String = host.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let path = std::env::temp_dir().join(format!("molf-orca-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Scratch(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Orca's projects on `host`, read over `ssh` (`program`) — through the
/// window's master connection when it holds one (`control`), else a link
/// of its own that `ssh` may ask its questions for in this terminal.
/// `Ok(None)`: the host has no Orca.
fn remote_reading(host: &str, program: &Path, control: &Path) -> Result<Option<Reading>, String> {
    let mut ssh = Command::new(program);
    ssh.arg("-T");
    if cfg!(unix) {
        ssh.args(["-o", "ControlMaster=auto"])
            .arg("-o")
            .arg(format!("ControlPath={}", control.display()))
            .args(["-o", "ControlPersist=60"]);
    }
    ssh.args(["-o", "ConnectTimeout=15", "--", host, REMOTE]).stdin(Stdio::null()).stderr(Stdio::piped());
    let output = ssh.output().map_err(|e| format!("ssh: {e}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or_default().to_string();
        return Err(if said.is_empty() { format!("ssh: {}", output.status) } else { said });
    }
    if output.stdout.is_empty() {
        return Ok(None);
    }
    let scratch = Scratch::new(host).map_err(|e| e.to_string())?;
    let mut tar = Command::new("tar")
        .arg("-xf")
        .arg("-")
        .arg("-C")
        .arg(&scratch.0)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("tar: {e}"))?;
    if let Some(mut stdin) = tar.stdin.take() {
        use std::io::Write as _;
        stdin.write_all(&output.stdout).map_err(|e| format!("tar: {e}"))?;
    }
    let untarred = tar.wait_with_output().map_err(|e| format!("tar: {e}"))?;
    if !untarred.status.success() {
        return Err(format!("tar: {}", String::from_utf8_lossy(&untarred.stderr).trim()));
    }
    let mut reading = Reading::default();
    for profile in profiles_in(&scratch.0) {
        let state = profile_state(&profile, Files::Copy)?;
        reading.extend(read(&state, &Value::Null).of_host(host));
    }
    Ok(Some(reading))
}

/// The command: read, merge, write, say what was done. The exit code is
/// the process's.
pub fn run(dirs: &Dirs) -> i32 {
    let Some(home) = dirs.home.clone() else {
        eprintln!("{}", t!("import-orca-not-found", path = "~"));
        return 1;
    };
    let settings_file = dirs.settings_file();
    let mut store = Store::<GuiSettings>::open(&settings_file, Platform::current());
    let hosts = store.settings().hosts.clone();

    // Each host's own Orca first: what it says of its repositories is newer
    // than what this machine's Orca saw of them (D394).
    let mut reading = Reading::default();
    let mut any = false;
    for host in &hosts {
        println!("{}", t!("import-orca-reading-host", host = host.as_str()));
        let control = molf_client::reach::control_path(&dirs.runtime, host);
        match remote_reading(host, Path::new("ssh"), &control) {
            Ok(Some(read)) => {
                any = true;
                reading.extend(read);
            }
            Ok(None) => println!("{}", t!("import-orca-none-on-host", host = host.as_str())),
            Err(detail) => {
                eprintln!("{}", t!("import-orca-host-unreadable", host = host.as_str(), detail = detail))
            }
        }
    }

    let orca = orca_dir(&home);
    let profiles = profiles_in(&orca);
    let environments: Value = std::fs::read(orca.join("orca-environments.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    for profile in &profiles {
        match profile_state(profile, Files::Orca) {
            Ok(state) => {
                any = true;
                reading.extend(read(&state, &environments));
            }
            Err(detail) => eprintln!("{}", t!("import-orca-unreadable", detail = detail)),
        }
    }
    if !any {
        eprintln!("{}", t!("import-orca-not-found", path = orca.display().to_string()));
        return 1;
    }

    let existing = store.snapshot().values.get("projects").and_then(Value::as_array).cloned().unwrap_or_default();
    let record = Record::load(&dirs.state);
    let (list, outcomes, record) = merge(&existing, &reading.found, &record);
    for outcome in &outcomes {
        for line in outcome_lines(outcome) {
            println!("{line}");
        }
    }
    for left in &reading.left {
        let line = match left {
            Left::Home { host: Some(host), path } => {
                t!("import-orca-skipped-home", path = path.as_str(), host = host.as_str())
            }
            Left::Home { host: None, path } => t!("import-orca-skipped-home-here", path = path.as_str()),
            Left::UnknownHost { host, path } => {
                t!("import-orca-skipped-host", path = path.as_str(), host = host.as_str())
            }
        };
        println!("{line}");
    }
    let path = settings_file.display().to_string();
    if list != existing {
        if let Err(error) = store.apply(store.snapshot().revision, &[Edit::set(&["projects"], &list)]) {
            eprintln!("{}", t!("import-orca-not-saved", reason = format!("{error:?}")));
            return 1;
        }
        println!("{}", t!("import-orca-written", path = path.as_str()));
    } else {
        println!("{}", t!("import-orca-nothing-new", path = path.as_str()));
    }
    // Written once the settings are: a record of values the file never
    // got would make them look like the person's next time.
    if let Err(error) = record.save(&dirs.state) {
        tracing::warn!("the record of the import was not written: {error}");
    }
    // A project of a host the window does not have shows nothing until it
    // has: said, not done — adding a host starts `ssh` and may put a server
    // there, which is the person's to choose.
    let mut missing: Vec<&str> = reading
        .found
        .iter()
        .filter_map(|f| f.host.as_deref())
        .filter(|h| !hosts.iter().any(|known| known == h))
        .collect();
    missing.dedup();
    for host in missing {
        println!("{}", t!("import-orca-not-a-host", host = host));
    }
    0
}

/// What the command says of one project, a line per thing done.
fn outcome_lines(outcome: &Outcome) -> Vec<String> {
    match outcome {
        Outcome::Added(Found { host: Some(host), name, path, .. }) => {
            vec![t!("import-orca-added", name = name.as_str(), path = path.as_str(), host = host.as_str())]
        }
        Outcome::Added(Found { host: None, name, path, .. }) => {
            vec![t!("import-orca-added-here", name = name.as_str(), path = path.as_str())]
        }
        Outcome::Changed { name, renamed_from, color, icon } => {
            let mut lines = Vec::new();
            if let Some(old) = renamed_from {
                lines.push(t!("import-orca-renamed", old = old.as_str(), name = name.as_str()));
            }
            if let Some(icon) = icon {
                lines.push(t!("import-orca-icon", name = name.as_str(), icon = icon.as_str()));
            }
            if let Some(color) = color {
                lines.push(t!("import-orca-color", name = name.as_str(), color = color.as_str()));
            }
            lines
        }
        Outcome::Kept { name } => vec![t!("import-orca-kept", name = name.as_str())],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What this machine's Orca had for its owner (2026-10-18), cut down:
    /// one repository here, five on an Orca server named `opolelink`, one
    /// of them seen with a worktree, the home folder as a workspace, and an
    /// old ssh host nothing names any more.
    fn fixture() -> (Map<String, Value>, Value) {
        let state = json!({
            "repos": [{
                "id": "e1ce", "path": "/Users/fleffy/Documents/Git/piano-learn", "displayName": "piano-learn",
                "badgeColor": "#EC4899", "repoIcon": { "type": "lucide", "name": "Sparkles" }, "kind": "git"
            }],
            "projects": [{
                "id": "repo:e1ce", "displayName": "piano-learn", "badgeColor": "#ec4899",
                "repoIcon": { "type": "lucide", "name": "Sparkles" }, "sourceRepoIds": ["e1ce"]
            }, {
                "id": "repo:678f", "displayName": "golove-frontend", "badgeColor": "#3b82f6",
                "repoIcon": { "type": "lucide", "name": "WandSparkles" }, "sourceRepoIds": ["678f"]
            }],
            "projectHostSetups": [{
                "hostId": "local", "repoId": "e1ce", "path": "/Users/fleffy/Documents/Git/piano-learn",
                "displayName": "piano-learn"
            }],
            "worktreeMeta": {
                "e1ce::/Users/fleffy/Documents/Git/piano-learn": { "hostId": "local" }
            },
            "workspaceSessionsByHostId": {
                "runtime:f9e6": {
                    "tabsByWorktree": {
                        "678f::/home/fleffy/Git/golove-frontend": [],
                        "4fa8::/home/fleffy/Git/nuder-brain": [],
                        "c0dc::/home/fleffy": []
                    },
                    "lastVisitedAtByWorktreeId": {
                        "runtime:f9e6|678f::/home/fleffy/Git/golove-frontend-feed-sound": 1
                    }
                },
                "ssh:gone": { "tabsByWorktree": { "aaaa::/srv/old": [] } }
            },
            "remoteLayoutSnapshots": {
                "f9e6": { "workspaces": {
                    "b5ff::/home/fleffy/Git/seoffy": {}, "03f8::/home/fleffy/Git/landiffy": {}
                } }
            },
            "ui": { "manualRepoOrder": [
                { "hostId": "runtime:f9e6", "repoId": "4fa8" },
                { "hostId": "runtime:f9e6", "repoId": "678f" },
                { "hostId": "local", "repoId": "e1ce" }
            ] },
            "sshTargets": []
        });
        let environments = json!({ "version": 1, "environments": [{ "id": "f9e6", "name": "opolelink" }] });
        let Value::Object(state) = state else { unreachable!() };
        (state, environments)
    }

    /// What the Orca server on opolelink itself had (2026-10-19), cut
    /// down: its own repositories, three marked with a website's favicon,
    /// one renamed, and the home folder.
    fn host_fixture() -> Map<String, Value> {
        let favicon = |domain: &str| json!({ "type": "image", "src": format!("https://www.google.com/s2/favicons?domain={domain}&sz=64"), "source": "favicon" });
        let state = json!({
            "repos": [
                { "id": "4fa8", "path": "/home/fleffy/Git/nuder-brain", "displayName": "nuder-brain",
                  "badgeColor": "#737373", "repoIcon": favicon("dreamaichat.com"), "kind": "git" },
                { "id": "678f", "path": "/home/fleffy/Git/golove-frontend", "displayName": "Golove",
                  "badgeColor": "#737373", "repoIcon": favicon("goloveai.com"), "kind": "git" },
                { "id": "b5ff", "path": "/home/fleffy/Git/seoffy", "displayName": "seoffy",
                  "badgeColor": "#22c55e", "repoIcon": { "type": "lucide", "name": "Layers" }, "kind": "git" },
                { "id": "9693", "path": "/home/fleffy/Git/u-projects-frontend", "displayName": "undress",
                  "badgeColor": "#f97316", "repoIcon": favicon("undress.app"), "kind": "git" },
                { "id": "c0dc", "path": "/home/fleffy", "displayName": "opolelink",
                  "badgeColor": "#8b5cf6", "repoIcon": { "type": "lucide", "name": "Server" }, "kind": "folder" }
            ],
            "ui": { "manualRepoOrder": [] }
        });
        let Value::Object(state) = state else { unreachable!() };
        state
    }

    #[test]
    fn lucide_names_are_spelled_as_their_files() {
        assert_eq!(lucide_name("Sparkles"), "sparkles");
        assert_eq!(lucide_name("WandSparkles"), "wand-sparkles");
        assert_eq!(lucide_name("Code2"), "code-2");
        assert_eq!(lucide_name("GitPullRequestDraft"), "git-pull-request-draft");
    }

    #[test]
    fn orcas_repositories_become_projects_on_their_hosts() {
        let (state, environments) = fixture();
        let reading = read(&state, &environments);
        let names: Vec<(Option<&str>, &str)> =
            reading.found.iter().map(|f| (f.host.as_deref(), f.name.as_str())).collect();
        assert_eq!(
            names,
            [
                (Some("opolelink"), "nuder-brain"),
                (Some("opolelink"), "golove-frontend"),
                (None, "piano-learn"),
                (Some("opolelink"), "seoffy"),
                (Some("opolelink"), "landiffy"),
            ],
            "Orca's own order first"
        );
        let piano = &reading.found[2];
        assert_eq!(piano.path, "/Users/fleffy/Documents/Git/piano-learn");
        assert_eq!((piano.color.as_deref(), piano.icon.as_deref()), (Some("#ec4899"), Some("sparkles")));
        let golove = &reading.found[1];
        assert_eq!(golove.path, "/home/fleffy/Git/golove-frontend", "the main checkout, not a worktree beside it");
        assert_eq!(golove.icon.as_deref(), Some("wand-sparkles"), "a remote repository's mark from `projects`");
        assert_eq!(
            reading.left,
            [
                Left::Home { host: Some("opolelink".into()), path: "/home/fleffy".into() },
                Left::UnknownHost { host: "ssh:gone".into(), path: "/srv/old".into() },
            ]
        );
    }

    /// D394: a host's own Orca says its repositories as its "local" ones;
    /// read from here they are that host's, their favicons marks of ours.
    #[test]
    fn a_hosts_own_orca_gives_that_hosts_projects_with_their_favicons() {
        let reading = read(&host_fixture(), &Value::Null).of_host("opolelink");
        let shape: Vec<(Option<&str>, &str, Option<&str>, Option<&str>)> = reading
            .found
            .iter()
            .map(|f| (f.host.as_deref(), f.name.as_str(), f.icon.as_deref(), f.color.as_deref()))
            .collect();
        assert_eq!(
            shape,
            [
                (Some("opolelink"), "nuder-brain", Some("favicon:dreamaichat.com"), Some("#737373")),
                (Some("opolelink"), "Golove", Some("favicon:goloveai.com"), Some("#737373")),
                (Some("opolelink"), "seoffy", Some("layers"), Some("#22c55e")),
                (Some("opolelink"), "undress", Some("favicon:undress.app"), Some("#f97316")),
            ]
        );
        assert_eq!(reading.left, [Left::Home { host: Some("opolelink".into()), path: "/home/fleffy".into() }]);
    }

    #[test]
    fn the_import_adds_once_and_keeps_what_the_person_set() {
        let (state, environments) = fixture();
        let found = read(&state, &environments).found;
        let mine = vec![json!({
            "name": "golove", "host": "opolelink", "path": "/home/fleffy/Git/golove-frontend", "color": "#000000",
            "unknown": true
        })];
        let (once, outcomes, record) = merge(&mine, &found, &Record::default());
        assert_eq!(once.len(), 5);
        assert_eq!(once[0]["name"], "golove", "the person's name stays");
        assert_eq!(once[0]["color"], "#000000", "and their colour");
        assert_eq!(once[0]["icon"], "wand-sparkles", "a mark they had not set is taken");
        assert_eq!(once[0]["unknown"], true, "a field this build does not know survives");
        assert_eq!(once[0].get("worktrees"), None, "the host's git lists them (D332, D394)");
        assert!(
            matches!(&outcomes[1], Outcome::Changed { name, icon: Some(_), color: None, renamed_from: None } if name == "golove"),
            "{:?}",
            outcomes[1]
        );
        let piano = once.iter().find(|p| p["name"] == "piano-learn").unwrap();
        assert_eq!(piano.get("host"), None, "this machine is said by saying nothing");
        assert_eq!(piano["color"], "#ec4899");

        let (twice, outcomes, again) = merge(&once, &found, &record);
        assert_eq!(twice, once, "a second run changes nothing");
        assert_eq!(again, record, "nor the record");
        assert!(outcomes.iter().all(|o| matches!(o, Outcome::Kept { .. })), "{outcomes:?}");

        let parsed: Vec<molf_settings::gui::Project> =
            twice.iter().map(|p| serde_json::from_value(p.clone()).unwrap()).collect();
        assert_eq!(parsed.len(), 5, "what is written is what the settings read");
    }

    /// D394, the owner's own case: projects added by hand under Orca's names
    /// with stand-in icons get the favicons Orca shows; a name that is the
    /// person's and a mark that is Orca's already stay. Once recorded, what
    /// the person changes here afterwards is theirs, and what Orca changes is
    /// followed.
    #[test]
    fn orcas_favicons_replace_stand_ins_and_the_person_s_changes_stay() {
        let found = read(&host_fixture(), &Value::Null).of_host("opolelink").found;
        let mine = vec![
            json!({ "name": "nuder-brain", "host": "opolelink", "path": "/home/fleffy/Git/nuder-brain",
                    "icon": "flask-conical", "color": "#73daca" }),
            json!({ "name": "Golove", "host": "opolelink", "path": "/home/fleffy/Git/golove-frontend",
                    "icon": "heart", "color": "#f7768e" }),
            json!({ "name": "seoffy", "host": "opolelink", "path": "/home/fleffy/Git/seoffy",
                    "icon": "layers", "color": "#22c55e" }),
            json!({ "name": "u-projects-frontend", "host": "opolelink", "path": "/home/fleffy/Git/u-projects-frontend",
                    "icon": "layout-dashboard", "color": "#c0caf5" }),
        ];
        let (once, outcomes, record) = merge(&mine, &found, &Record::default());
        let look = |list: &[Value], i: usize| {
            (list[i]["name"].as_str().unwrap().to_string(), list[i]["icon"].clone(), list[i]["color"].clone())
        };
        assert_eq!(look(&once, 0), ("nuder-brain".into(), json!("favicon:dreamaichat.com"), json!("#737373")));
        assert_eq!(look(&once, 1), ("Golove".into(), json!("favicon:goloveai.com"), json!("#737373")));
        assert_eq!(look(&once, 2), ("seoffy".into(), json!("layers"), json!("#22c55e")), "Orca's already");
        assert_eq!(look(&once, 3), ("undress".into(), json!("favicon:undress.app"), json!("#f97316")), "renamed");
        assert!(matches!(&outcomes[2], Outcome::Kept { .. }));
        assert!(
            matches!(&outcomes[3], Outcome::Changed { renamed_from: Some(old), .. } if old == "u-projects-frontend")
        );

        // The person picks another mark for Golove and renames seoffy;
        // Orca recolours undress.
        let mut changed = once.clone();
        changed[1]["icon"] = json!("rocket");
        changed[2]["name"] = json!("SEO");
        let mut found = found.clone();
        found.iter_mut().find(|f| f.name == "undress").unwrap().color = Some("#ec4899".into());
        let (twice, _, _) = merge(&changed, &found, &record);
        assert_eq!(twice[1]["icon"], "rocket", "the person's mark stays");
        assert_eq!(twice[2]["name"], "SEO", "and their name");
        assert_eq!(twice[3]["color"], "#ec4899", "Orca's change is followed");
        assert_eq!(twice[0], once[0]);
    }

    #[test]
    fn a_worktree_already_filed_under_a_project_is_not_a_project_again() {
        let found = vec![Found {
            host: Some("box".into()),
            name: "app-fix".into(),
            path: "/w/app-fix".into(),
            color: Some("#000000".into()),
            icon: Some("favicon:example.com".into()),
        }];
        let existing = vec![json!({ "name": "app", "host": "box", "path": "/w/app", "worktrees": ["/w/app-fix/"] })];
        let (list, outcomes, _) = merge(&existing, &found, &Record::default());
        assert_eq!(list, existing, "nor does its look become the project's");
        assert_eq!(outcomes, [Outcome::Kept { name: "app".into() }]);
    }

    #[test]
    fn the_record_goes_into_its_file_and_comes_back() {
        let found = read(&host_fixture(), &Value::Null).of_host("opolelink").found;
        let (_, _, record) = merge(&[], &found, &Record::default());
        let temp = tempfile::tempdir().unwrap();
        record.save(temp.path()).unwrap();
        assert_eq!(Record::load(temp.path()), record);
        assert_eq!(Record::load(&temp.path().join("none")), Record::default(), "the first run has none");
    }

    #[test]
    fn a_database_path_is_an_immutable_uri() {
        let path = Path::new("/Users/me/Library/Application Support/orca/p#1/profile-state.db");
        assert_eq!(
            sqlite_uri(path),
            "file:/Users/me/Library/Application%20Support/orca/p%231/profile-state.db?immutable=1&mode=ro"
        );
        let rows = br#"[{"domain":"repos","payload":"[{\"id\":\"a\"}]"},{"domain":"bad","payload":"{"}]"#;
        let state = documents(rows).unwrap();
        assert_eq!(state["repos"], json!([{ "id": "a" }]));
        assert!(!state.contains_key("bad"), "a document that is not JSON is left out");
    }

    #[test]
    fn home_folders_are_left_out() {
        assert!(is_home("/home/fleffy"));
        assert!(is_home("/Users/fleffy/"));
        assert!(is_home("/root"));
        assert!(!is_home("/home/fleffy/Git"));
        assert!(!is_home("/srv/app"));
    }

    /// D394: another host's Orca comes over `ssh` as a `tar` of its
    /// profiles, read here — through a stand-in `ssh` that runs the
    /// command's `sh` here, over a folder made to look like a home with
    /// Orca in it.
    #[cfg(unix)]
    #[test]
    fn another_hosts_orca_is_read_over_ssh() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let profile = home.join(".config/orca/profiles/local-default");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("orca-data.json"), Value::Object(host_fixture()).to_string()).unwrap();
        // The last argument is the command; it runs with this home.
        let ssh = temp.path().join("ssh");
        let script = format!(
            "#!/bin/sh\nfor last; do :; done\nHOME='{}' XDG_CONFIG_HOME= exec /bin/sh -c \"$last\"\n",
            home.display()
        );
        std::fs::write(&ssh, script).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let control = temp.path().join("ssh-0");
        let reading = remote_reading("opolelink", &ssh, &control).unwrap().expect("an Orca there");
        assert_eq!(reading, read(&host_fixture(), &Value::Null).of_host("opolelink"));

        let empty = temp.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let bare = temp.path().join("bare-ssh");
        let script = format!(
            "#!/bin/sh\nfor last; do :; done\nHOME='{}' XDG_CONFIG_HOME= exec /bin/sh -c \"$last\"\n",
            empty.display()
        );
        std::fs::write(&bare, script).unwrap();
        std::fs::set_permissions(&bare, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(remote_reading("plain", &bare, &control), Ok(None), "no Orca there");
    }
}
