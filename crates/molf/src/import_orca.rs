//! `molf --import-orca` (spec/sessions.md S12, D290): the repositories Orca
//! knows, as projects of `settings.json` — each on its host, with its
//! worktrees, its colour and its icon. Run once by a person moving over;
//! run again it adds only what is new.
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
//!   `badgeColor`, `repoIcon` (`{type: "lucide", name: "Sparkles"}`);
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
//! in `hosts`. Only what this machine's Orca has seen is here: a repository
//! added on the other end and never opened from here is not.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
};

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
    pub worktrees: Vec<String>,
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

fn icon_of(value: Option<&Value>) -> Option<String> {
    let icon = value?;
    if icon.get("type")?.as_str()? != "lucide" {
        return None;
    }
    Some(lucide_name(icon.get("name")?.as_str()?))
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
        let mut worktrees: Vec<String> = repo.paths.iter().filter(|p| **p != main).cloned().collect();
        worktrees.sort();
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
        let name = repo.name.unwrap_or_else(|| main.rsplit('/').next().unwrap_or(&main).to_string());
        reading.found.push(Found { host, name, path: main, worktrees, color: repo.color, icon: repo.icon });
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

/// What one project of Orca's did to the file.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Added(Found),
    /// Folders added to a project that was there.
    Extended {
        name: String,
        count: usize,
    },
    Kept {
        name: String,
    },
}

/// `found` into the entries of `projects` as the file has them: a project
/// already there by host and folder — or holding the folder as a worktree
/// — gets the worktrees it lacks, and a colour and an icon only where it
/// has none: what the person set stays. The rest go at the end. Run twice,
/// the second run changes nothing.
pub fn merge(existing: &[Value], found: &[Found]) -> (Vec<Value>, Vec<Outcome>) {
    let mut list = existing.to_vec();
    let mut outcomes = Vec::new();
    let host_of = |entry: &Value| entry.get("host").and_then(Value::as_str).map(str::to_string);
    let folders_of = |entry: &Value| -> Vec<String> {
        let path = entry.get("path").and_then(Value::as_str).map(|p| p.trim_end_matches('/').to_string());
        let worktrees = entry.get("worktrees").and_then(Value::as_array).into_iter().flatten();
        path.into_iter()
            .chain(worktrees.filter_map(|w| w.as_str()).map(|w| w.trim_end_matches('/').to_string()))
            .collect()
    };
    for project in found {
        let at =
            list.iter().position(|entry| host_of(entry) == project.host && folders_of(entry).contains(&project.path));
        let Some(at) = at else {
            let mut entry = Map::new();
            entry.insert("name".into(), json!(project.name));
            if let Some(host) = &project.host {
                entry.insert("host".into(), json!(host));
            }
            entry.insert("path".into(), json!(project.path));
            if !project.worktrees.is_empty() {
                entry.insert("worktrees".into(), json!(project.worktrees));
            }
            if let Some(color) = &project.color {
                entry.insert("color".into(), json!(color));
            }
            if let Some(icon) = &project.icon {
                entry.insert("icon".into(), json!(icon));
            }
            list.push(Value::Object(entry));
            outcomes.push(Outcome::Added(project.clone()));
            continue;
        };
        let known = folders_of(&list[at]);
        let Some(entry) = list[at].as_object_mut() else { continue };
        let name = entry.get("name").and_then(Value::as_str).unwrap_or(&project.name).to_string();
        let new: Vec<&String> = project.worktrees.iter().filter(|w| !known.contains(w)).collect();
        if !new.is_empty() {
            let worktrees = entry.entry("worktrees").or_insert_with(|| json!([]));
            if !worktrees.is_array() {
                *worktrees = json!([]);
            }
            if let Some(worktrees) = worktrees.as_array_mut() {
                worktrees.extend(new.iter().map(|w| json!(w)));
            }
        }
        for (field, value) in [("color", &project.color), ("icon", &project.icon)] {
            if let Some(value) = value
                && !entry.contains_key(field)
            {
                entry.insert(field.into(), json!(value));
            }
        }
        outcomes.push(match new.len() {
            0 => Outcome::Kept { name },
            count => Outcome::Extended { name, count },
        });
    }
    (list, outcomes)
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

/// One profile's documents: from its database through `sqlite3`, else
/// from `orca-data.json`.
///
/// The database is in WAL mode. While Orca runs, its `-shm` is there and a
/// read-only open sees the latest state, the WAL included. With Orca closed
/// the `-shm` is gone, and a read-only connection may not make one: the
/// open fails (`unable to open database file`). Then nothing is pending in
/// a WAL either, and the file is read as immutable — still without writing
/// a byte beside Orca's files.
fn profile_state(profile: &Path) -> Result<Map<String, Value>, String> {
    let database = profile.join("profile-state.db");
    if database.is_file() {
        let sqlite =
            ["/usr/bin/sqlite3", "sqlite3"].into_iter().find(|p| !p.starts_with('/') || Path::new(p).is_file());
        let query = "select domain, payload from profile_state_documents";
        let opens: [Vec<String>; 2] = [
            vec!["-readonly".into(), "-json".into(), database.to_string_lossy().into_owned()],
            vec!["-json".into(), sqlite_uri(&database)],
        ];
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

/// The command: read, merge, write, say what was done. The exit code is
/// the process's.
pub fn run(dirs: &Dirs) -> i32 {
    let Some(home) = dirs.home.clone() else {
        eprintln!("{}", t!("import-orca-not-found", path = "~"));
        return 1;
    };
    let orca = orca_dir(&home);
    let profiles: Vec<PathBuf> = std::fs::read_dir(orca.join("profiles"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    if profiles.is_empty() {
        eprintln!("{}", t!("import-orca-not-found", path = orca.display().to_string()));
        return 1;
    }
    let environments: Value = std::fs::read(orca.join("orca-environments.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let mut reading = Reading::default();
    for profile in &profiles {
        match profile_state(profile) {
            Ok(state) => {
                let read = read(&state, &environments);
                reading.found.extend(read.found.into_iter().filter(|f| !reading.found.contains(f)).collect::<Vec<_>>());
                reading.left.extend(read.left);
            }
            Err(detail) => eprintln!("{}", t!("import-orca-unreadable", detail = detail)),
        }
    }

    let settings_file = dirs.settings_file();
    let mut store = Store::<GuiSettings>::open(&settings_file, Platform::current());
    let existing = store.snapshot().values.get("projects").and_then(Value::as_array).cloned().unwrap_or_default();
    let (list, outcomes) = merge(&existing, &reading.found);
    for outcome in &outcomes {
        let line = match outcome {
            Outcome::Added(Found { host: Some(host), name, path, .. }) => {
                t!("import-orca-added", name = name.as_str(), path = path.as_str(), host = host.as_str())
            }
            Outcome::Added(Found { host: None, name, path, .. }) => {
                t!("import-orca-added-here", name = name.as_str(), path = path.as_str())
            }
            Outcome::Extended { name, count } => {
                let count = *count;
                t!("import-orca-extended", name = name.as_str(), count = count)
            }
            Outcome::Kept { name } => t!("import-orca-kept", name = name.as_str()),
        };
        println!("{line}");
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
    // A project of a host the window does not have shows nothing until it
    // has: said, not done — adding a host starts `ssh` and may put a server
    // there, which is the person's to choose.
    let hosts = &store.settings().hosts;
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
        assert_eq!(golove.path, "/home/fleffy/Git/golove-frontend");
        assert_eq!(golove.worktrees, ["/home/fleffy/Git/golove-frontend-feed-sound"]);
        assert_eq!(golove.icon.as_deref(), Some("wand-sparkles"), "a remote repository's mark from `projects`");
        assert_eq!(
            reading.left,
            [
                Left::Home { host: Some("opolelink".into()), path: "/home/fleffy".into() },
                Left::UnknownHost { host: "ssh:gone".into(), path: "/srv/old".into() },
            ]
        );
    }

    #[test]
    fn the_import_adds_once_and_keeps_what_the_person_set() {
        let (state, environments) = fixture();
        let found = read(&state, &environments).found;
        let mine = vec![json!({
            "name": "golove", "host": "opolelink", "path": "/home/fleffy/Git/golove-frontend", "color": "#000000",
            "unknown": true
        })];
        let (once, outcomes) = merge(&mine, &found);
        assert_eq!(once.len(), 5);
        assert_eq!(once[0]["name"], "golove", "the person's name stays");
        assert_eq!(once[0]["color"], "#000000", "and their colour");
        assert_eq!(once[0]["icon"], "wand-sparkles", "a mark they had not set is taken");
        assert_eq!(once[0]["unknown"], true, "a field this build does not know survives");
        assert_eq!(once[0]["worktrees"], json!(["/home/fleffy/Git/golove-frontend-feed-sound"]));
        assert!(matches!(&outcomes[1], Outcome::Extended { name, count: 1 } if name == "golove"));
        let piano = once.iter().find(|p| p["name"] == "piano-learn").unwrap();
        assert_eq!(piano.get("host"), None, "this machine is said by saying nothing");
        assert_eq!(piano["color"], "#ec4899");

        let (twice, outcomes) = merge(&once, &found);
        assert_eq!(twice, once, "a second run changes nothing");
        assert!(outcomes.iter().all(|o| matches!(o, Outcome::Kept { .. })), "{outcomes:?}");

        let parsed: Vec<molf_settings::gui::Project> =
            twice.iter().map(|p| serde_json::from_value(p.clone()).unwrap()).collect();
        assert_eq!(parsed.len(), 5, "what is written is what the settings read");
    }

    #[test]
    fn a_worktree_already_filed_under_a_project_is_not_a_project_again() {
        let found = vec![Found {
            host: Some("box".into()),
            name: "app-fix".into(),
            path: "/w/app-fix".into(),
            worktrees: vec![],
            color: None,
            icon: None,
        }];
        let existing = vec![json!({ "name": "app", "host": "box", "path": "/w/app", "worktrees": ["/w/app-fix/"] })];
        let (list, outcomes) = merge(&existing, &found);
        assert_eq!(list, existing);
        assert_eq!(outcomes, [Outcome::Kept { name: "app".into() }]);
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
}
