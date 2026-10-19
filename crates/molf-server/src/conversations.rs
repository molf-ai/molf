//! The agents' past conversations under some folders (S13, D290): what the
//! list offers to resume under a project. Claude Code keeps one transcript
//! per conversation, `<config>/projects/<folder>/<id>.jsonl`, the folder
//! spelled with every character but letters and digits as `-`; `<config>`
//! is `~/.claude`, or another directory a second account runs with
//! (`CLAUDE_CONFIG_DIR`) — every `~/.claude*` that has `projects` in it.
//!
//! Read here, on the machine the transcripts are on, and not by the window:
//! a host on the other end of `ssh` has its files only there. Only the
//! head and the tail of a transcript are read — they run to tens of
//! megabytes; the folder and the first prompt are at the head, the name
//! Claude gives the conversation is rewritten as it goes and its latest is
//! near the end.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use molf_proto::{Conversation, Repo, WirePath};
use serde_json::Value;

/// How much of a transcript's beginning is read: its folder and first prompt.
const HEAD: u64 = 64 * 1024;
/// How much of its end: the latest name.
const TAIL: u64 = 256 * 1024;
/// The longest title, in characters.
const TITLE: usize = 100;
/// Transcripts read per folder at most, for `limit` that it takes: the
/// spelling of a folder also matches its siblings (`app` and `app-fix`).
/// A directory passed over whole — a gone folder's, a nested repository's
/// — costs its newest transcript once (a gone folder's only its head), not
/// a share of these (D446).
const READ_PER_ANSWER: usize = 4;

/// Claude Code's spelling of a folder as a directory name.
pub(crate) fn spelled(folder: &Path) -> String {
    folder.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// Every configuration directory of Claude Code in `home` that has
/// transcripts, the default one first; `None` names the default.
pub(crate) fn configs(home: &Path, extra: Option<PathBuf>) -> Vec<(PathBuf, Option<PathBuf>)> {
    let default = home.join(".claude");
    let mut found = vec![(default.clone(), None)];
    let mut others: Vec<PathBuf> = fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".claude-"))
        .map(|entry| entry.path())
        .collect();
    others.extend(extra.filter(|dir| *dir != default));
    others.sort();
    others.dedup();
    found.extend(others.into_iter().map(|dir| (dir.clone(), Some(dir))));
    found.retain(|(dir, _)| dir.join("projects").is_dir());
    found
}

/// A transcript that may be one of the answer.
struct Candidate {
    path: PathBuf,
    modified: u64,
    config: Option<PathBuf>,
}

fn candidates(configs: &[(PathBuf, Option<PathBuf>)], folder: &Path) -> Vec<Candidate> {
    let spelled = spelled(folder);
    let mut found = Vec::new();
    for (dir, config) in configs {
        let projects = dir.join("projects");
        for entry in fs::read_dir(&projects).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            // The folder itself, and folders inside it — which the same
            // spelling cannot tell from its siblings: the transcript's own
            // folder decides later.
            if name != spelled && !name.starts_with(&format!("{spelled}-")) {
                continue;
            }
            for file in fs::read_dir(entry.path()).into_iter().flatten().flatten() {
                let path = file.path();
                let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                // A subagent's side conversation is not one to resume.
                if path.extension().is_none_or(|e| e != "jsonl") || stem.starts_with("agent-") {
                    continue;
                }
                let modified = file
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                found.push(Candidate { path, modified, config: config.clone() });
            }
        }
    }
    found.sort_by_key(|c| std::cmp::Reverse(c.modified));
    found
}

/// The first `len` bytes from `from`, as whole lines: a cut line at either
/// end is dropped.
fn lines_at(file: &mut File, from: u64, len: u64, size: u64) -> Vec<String> {
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(from)).is_err() || file.take(len).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if from > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    if from + len < size {
        lines.pop();
    }
    lines
}

/// What a person typed as a prompt, if this line is one: not a command's
/// tags, not what Claude Code adds on its own.
fn prompt(line: &Value) -> Option<String> {
    if line.get("type")?.as_str()? != "user" || line.get("isMeta").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let content = line.get("message")?.get("content")?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => {
            blocks.iter().find(|b| b.get("type").and_then(Value::as_str) == Some("text"))?.get("text")?.as_str()?.into()
        }
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty() && !text.starts_with('<') && !text.starts_with("Caveat:")).then(|| text.to_string())
}

/// One line, at most `TITLE` characters.
fn shortened(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(TITLE) {
        Some((cut, _)) => format!("{}…", flat[..cut].trim_end()),
        None => flat,
    }
}

fn parsed(lines: &[String]) -> Vec<Value> {
    lines.iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// A transcript read as far as its head: the folder it ran in is there.
/// Its end is read only for a conversation that is listed — one whose
/// folder is gone is passed over on its head alone (D446).
struct Opened {
    file: File,
    size: u64,
    head: Vec<Value>,
    cwd: PathBuf,
}

/// `None` for a transcript that names no folder.
fn open(path: &Path) -> Option<Opened> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let head = parsed(&lines_at(&mut file, 0, HEAD, size));
    let cwd = head.iter().find_map(|line| line.get("cwd")?.as_str()).map(PathBuf::from)?;
    Some(Opened { file, size, head, cwd })
}

/// The folder a transcript's first lines name: what the trash spells a
/// conversation's other directories by (D444).
pub(crate) fn folder_of(path: &Path) -> Option<PathBuf> {
    open(path).map(|opened| opened.cwd)
}

impl Opened {
    /// Its title: the name the person gave it, else the latest Claude gave
    /// it, else its first prompt. `None` for a conversation with nothing
    /// said in it.
    fn title(mut self) -> Option<String> {
        let size = self.size;
        let tail = if size > HEAD {
            parsed(&lines_at(&mut self.file, size.saturating_sub(TAIL).max(HEAD), TAIL, size))
        } else {
            Vec::new()
        };
        let head = &self.head;
        let latest = |kind: &str, field: &str| {
            head.iter()
                .chain(&tail)
                .filter(|line| line.get("type").and_then(Value::as_str) == Some(kind))
                .filter_map(|line| line.get(field)?.as_str())
                .rfind(|title| !title.trim().is_empty())
                .map(str::to_string)
        };
        let title = latest("custom-title", "customTitle")
            .or_else(|| latest("ai-title", "aiTitle"))
            .or_else(|| head.iter().find_map(prompt))?;
        Some(shortened(&title))
    }
}

/// When a conversation of Claude Code last wrote in `folder` itself, in
/// seconds since the Unix epoch, across every account: a worktree's last
/// sign of life when nothing was committed there (D351). The folder's own
/// spelling only — its siblings' (`app-fix` beside `app`) are theirs.
pub fn last_used(home: &Path, folder: &Path) -> Option<u64> {
    let configs = configs(home, std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from));
    let spelled = spelled(folder);
    configs
        .iter()
        .flat_map(|(dir, _)| fs::read_dir(dir.join("projects").join(&spelled)).into_iter().flatten().flatten())
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|entry| entry.metadata().and_then(|m| m.modified()).ok())
        .filter_map(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|since| since.as_secs())
        .max()
}

/// The folder a conversation ran in, as it is now.
#[derive(Clone)]
enum Now {
    /// Removed — a worktree taken away, say: there is nothing to resume it
    /// in, as the window resumes a conversation in its folder (S13, D446).
    Gone,
    /// There, in this repository or in none.
    There(Option<Repo>),
}

/// Where `cwd` stands now, and the repository it is in, as a session's is
/// found (D441): what the window files a conversation by, so that one of a
/// repository nested in a project's folder does not land under that
/// project. Found once per folder in a listing — many conversations ran in
/// one folder, and the walk up reads a few small files at every level.
/// Without the branch: today's is not the one the conversation ran on.
fn now(cwd: &Path, known: &mut HashMap<PathBuf, Now>) -> Now {
    known
        .entry(cwd.to_path_buf())
        .or_insert_with(|| {
            if !cwd.is_dir() {
                return Now::Gone;
            }
            Now::There(crate::repo::resolve(cwd).map(|repo| Repo { branch: None, ..repo }))
        })
        .clone()
}

/// Whether `repo` is another repository nested in the asked `folder`,
/// between it and the conversation's folder (D446): its checkout inside
/// the folder, its root neither the folder nor above it. The window does
/// not file such a conversation under the folder (`molf_core::projects`,
/// `claims`, D441 — the same test; the daemon leaves the client's rules to
/// the client and keeps only this one, to count by).
fn nested(folder: &Path, repo: Option<&Repo>) -> bool {
    repo.is_some_and(|repo| !(folder.starts_with(repo.worktree.as_path()) || folder.starts_with(repo.root.as_path())))
}

/// The conversations that ran in each of `folders` or inside it, newest
/// first, none twice; each with the repository its folder is in, none
/// whose folder is gone.
///
/// At most `limit` per folder of those the folder takes (D446): one in
/// another repository nested in it does not count — the window files it
/// under that repository, not under the folder, and `~/Git` would
/// otherwise answer its eight newest from the repositories in it and none
/// of its own. Such a conversation is still listed, the newest of each of
/// Claude Code's directories, and its directory passed over after it: a
/// pattern's folder (`/g/seoffy-*`) is asked by its parent, and a
/// worktree beside a project (`/g/app-fix`) only by a folder around it —
/// the window files them. A gone folder's directory is passed over at
/// once. So a folder reads at most `limit * READ_PER_ANSWER` transcripts
/// it may take and one per other directory, not every transcript of every
/// repository under it. A directory is one folder's spelling, and
/// two folders may spell alike (`/g/a-b`, `/g/a/b`): the newest decides
/// for both, as rare as it is.
pub fn list(home: &Path, folders: &[PathBuf], limit: usize) -> Vec<Conversation> {
    let configs = configs(home, std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from));
    let mut found: Vec<Conversation> = Vec::new();
    let mut places: HashMap<PathBuf, Now> = HashMap::new();
    // Claude Code's directories of folders that are gone: for every folder
    // asked. Those of nested repositories are per folder — `/g/app` is
    // nested in `/g`, not in itself.
    let mut gone: HashSet<PathBuf> = HashSet::new();
    for folder in folders.iter().filter(|f| f.is_absolute()) {
        let (mut taken, mut looked) = (0, 0);
        let mut nested_dirs: HashSet<PathBuf> = HashSet::new();
        for candidate in candidates(&configs, folder) {
            if taken == limit || looked == limit * READ_PER_ANSWER {
                break;
            }
            let dir = candidate.path.parent().map(Path::to_path_buf).unwrap_or_default();
            if gone.contains(&dir) || nested_dirs.contains(&dir) {
                continue;
            }
            let Some(id) = candidate.path.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
            if let Some(known) = found.iter().find(|c| c.id == id) {
                if nested(folder, known.repo.as_ref()) {
                    nested_dirs.insert(dir);
                } else {
                    (taken, looked) = (taken + 1, looked + 1);
                }
                continue;
            }
            let Some(opened) = open(&candidate.path).filter(|opened| opened.cwd.starts_with(folder)) else {
                looked += 1;
                continue;
            };
            let Now::There(repo) = now(&opened.cwd, &mut places) else {
                gone.insert(dir);
                continue;
            };
            let cwd = opened.cwd.clone();
            let Some(title) = opened.title() else {
                looked += 1;
                continue;
            };
            if nested(folder, repo.as_ref()) {
                nested_dirs.insert(dir);
            } else {
                (taken, looked) = (taken + 1, looked + 1);
            }
            found.push(Conversation {
                agent: "claude".into(),
                id,
                cwd: WirePath::new(cwd),
                title,
                modified: candidate.modified,
                config_dir: candidate.config.map(WirePath::new),
                repo,
            });
        }
        tracing::debug!(
            folder = %folder.display(),
            taken,
            looked,
            nested = nested_dirs.len(),
            "conversations listed under a folder"
        );
    }
    if !gone.is_empty() {
        tracing::debug!(directories = gone.len(), "conversations passed over: their folders are gone");
    }
    found.sort_by_key(|c| std::cmp::Reverse(c.modified));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(value: serde_json::Value) -> String {
        format!("{value}\n")
    }

    /// A transcript as Claude Code writes it: settings lines, then lines
    /// that carry the folder, the prompts, and names given on the way.
    fn transcript(cwd: &str, prompt: &str, titles: &[(&str, &str)]) -> String {
        let mut text = line(serde_json::json!({ "type": "permission-mode", "permissionMode": "default" }));
        text += &line(serde_json::json!({ "type": "user", "cwd": cwd, "isMeta": true,
            "message": { "role": "user", "content": "<local-command-caveat>Caveat: …</local-command-caveat>" } }));
        text += &line(serde_json::json!({ "type": "user", "cwd": cwd,
            "message": { "role": "user", "content": [{ "type": "text", "text": prompt }, { "type": "image" }] } }));
        for (kind, title) in titles {
            let field = if *kind == "ai-title" { "aiTitle" } else { "customTitle" };
            text += &line(serde_json::json!({ "type": kind, field: title }));
        }
        text
    }

    fn write(home: &Path, config: &str, folder: &str, id: &str, text: &str) -> PathBuf {
        let dir = home.join(config).join("projects").join(spelled(Path::new(folder)));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{id}.jsonl"));
        fs::write(&path, text).unwrap();
        path
    }

    /// The folder a transcript ran in and its title, as the listing reads
    /// them.
    fn read(path: &Path) -> Option<(PathBuf, String)> {
        let opened = open(path)?;
        let cwd = opened.cwd.clone();
        Some((cwd, opened.title()?))
    }

    /// A conversation of Claude Code's in `folder`, last written at `secs`.
    fn talked(home: &Path, folder: &Path, id: &str, secs: u64) {
        let text = folder.display().to_string();
        let path = write(home, ".claude", &text, id, &transcript(&text, id, &[]));
        let at = UNIX_EPOCH + std::time::Duration::from_secs(secs);
        File::options().write(true).open(&path).unwrap().set_modified(at).unwrap();
    }

    /// A repository's main checkout at `folder`, as `repo.rs` knows one.
    fn repository(folder: &Path) {
        fs::create_dir_all(folder.join(".git")).unwrap();
        fs::write(folder.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    fn ids(found: &[Conversation]) -> Vec<&str> {
        found.iter().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn a_folder_is_spelled_as_claude_code_spells_it() {
        assert_eq!(spelled(Path::new("/home/fleffy/Git/golove-frontend")), "-home-fleffy-Git-golove-frontend");
        assert_eq!(spelled(Path::new("/Users/me/my.app")), "-Users-me-my-app");
    }

    #[test]
    fn the_title_is_the_given_name_then_claudes_then_the_first_prompt() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let plain = write(home, ".claude", "/w/app", "a", &transcript("/w/app", "fix   the\ntests", &[]));
        assert_eq!(read(&plain), Some((PathBuf::from("/w/app"), "fix the tests".into())));
        let named = transcript("/w/app", "x", &[("ai-title", "Old"), ("ai-title", "Flaky tests fixed")]);
        let named = write(home, ".claude", "/w/app", "b", &named);
        assert_eq!(read(&named).unwrap().1, "Flaky tests fixed", "Claude's latest name");
        let renamed = transcript("/w/app", "x", &[("custom-title", "mine"), ("ai-title", "Claude's")]);
        let renamed = write(home, ".claude", "/w/app", "c", &renamed);
        assert_eq!(read(&renamed).unwrap().1, "mine", "the person's name wins");
        let silent = line(serde_json::json!({ "type": "permission-mode", "permissionMode": "default" }));
        let silent = write(home, ".claude", "/w/app", "d", &silent);
        assert_eq!(read(&silent), None, "nothing said, nothing to resume");
        let long = write(home, ".claude", "/w/app", "e", &transcript("/w/app", &"word ".repeat(60), &[]));
        assert!(read(&long).unwrap().1.ends_with('…'));
    }

    #[test]
    fn a_long_transcript_is_named_from_its_end() {
        let temp = tempfile::tempdir().unwrap();
        let mut text = transcript("/w/app", "first", &[("ai-title", "Early name")]);
        let filler = line(serde_json::json!({ "type": "assistant", "message": { "content": "x".repeat(1000) } }));
        while (text.len() as u64) < HEAD + TAIL + 10_000 {
            text += &filler;
        }
        text += &line(serde_json::json!({ "type": "ai-title", "aiTitle": "Late name" }));
        let path = write(temp.path(), ".claude", "/w/app", "a", &text);
        assert_eq!(read(&path).unwrap().1, "Late name");
    }

    #[test]
    fn conversations_under_a_folder_from_every_config_newest_first() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let (app, fix) = (home.join("w/app"), home.join("w/app-fix"));
        let src = app.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&fix).unwrap();
        let text = |p: &Path| p.display().to_string();
        write(home, ".claude", &text(&app), "one", &transcript(&text(&app), "first", &[]));
        write(home, ".claude", &text(&src), "two", &transcript(&text(&src), "inside", &[]));
        write(home, ".claude", &text(&fix), "sibling", &transcript(&text(&fix), "beside", &[]));
        write(home, ".claude", &text(&app), "agent-123", &transcript(&text(&app), "a subagent", &[]));
        write(home, ".claude-secondary", &text(&app), "three", &transcript(&text(&app), "other account", &[]));
        let found = list(home, std::slice::from_ref(&app), 10);
        let mut ids = ids(&found);
        ids.sort();
        assert_eq!(ids, ["one", "three", "two"], "inside it, not beside it; no subagent");
        let secondary = found.iter().find(|c| c.id == "three").unwrap();
        assert_eq!(secondary.config_dir, Some(WirePath::new(home.join(".claude-secondary"))));
        assert_eq!(found.iter().find(|c| c.id == "one").unwrap().config_dir, None, "the default needs no setting");

        let both = list(home, &[app, fix], 1);
        assert_eq!(both.len(), 2, "one per folder: {both:?}");
        assert!(both.iter().any(|c| c.id == "sibling"));
        assert!(list(home, &[PathBuf::from("relative")], 5).is_empty());
    }

    /// D446: a folder's `limit` counts only what it takes. `~/Git` with ten
    /// newer conversations in a repository nested in it and one older in
    /// itself answers that one, with eight asked — and of the repository's
    /// only the newest, its directory passed over after it; asked by its
    /// own folder, the repository's are all its own. Without the rule the
    /// ten fill the eight and `own` is not listed.
    #[test]
    fn a_folder_counts_only_the_conversations_it_takes() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let git = home.join("Git");
        let brain = git.join("nuder-brain");
        repository(&brain);
        talked(&home, &git, "own", 10);
        for n in 0..10 {
            talked(&home, &brain, &format!("deep{n}"), 1_000 + n);
        }
        let found = list(&home, std::slice::from_ref(&git), 8);
        assert_eq!(ids(&found), ["deep9", "own"], "its own one, and the newest of the repository's for the window");
        assert_eq!(list(&home, std::slice::from_ref(&brain), 8).len(), 8, "the repository's own folder takes them");
        let both = list(&home, &[git.clone(), brain.clone()], 8);
        assert_eq!(both.len(), 9, "eight of the repository and the folder's own: {:?}", ids(&both));
        assert!(both.iter().any(|c| c.id == "own"));
    }

    /// D446: a conversation whose folder is gone — a worktree beside a
    /// repository in `~/Git`, removed, its transcripts still in
    /// `~/.claude/projects` — is not listed and not counted: there is
    /// nothing to resume it in, and with no repository found for it the
    /// folder around it would take it.
    #[test]
    fn a_conversation_whose_folder_is_gone_is_not_listed() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let git = home.join("Git");
        let app = git.join("golove-frontend");
        repository(&app);
        let notes = git.join("notes");
        fs::create_dir_all(&notes).unwrap();
        let sound = git.join("golove-frontend-feed-sound");
        fs::create_dir_all(sound.join("src")).unwrap();
        talked(&home, &notes, "here", 10);
        talked(&home, &sound, "sound1", 20);
        talked(&home, &sound, "sound2", 30);
        talked(&home, &sound.join("src"), "inside", 25);
        let there = list(&home, std::slice::from_ref(&git), 8);
        assert!(ids(&there).contains(&"sound2") && ids(&there).contains(&"inside"), "while it is there");
        fs::remove_dir_all(&sound).unwrap();
        assert_eq!(ids(&list(&home, std::slice::from_ref(&git), 1)), ["here"], "gone, and not counted");
        assert_eq!(ids(&list(&home, &[git, app], 8)), ["here"]);
    }

    /// D441: each conversation listed says the repository its folder is in
    /// — the checkout and the repository's root, a worktree inside it as
    /// such — and none for a folder in no repository; no branch.
    #[test]
    fn a_listed_conversation_names_the_repository_it_ran_in() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let git = home.join("Git");
        let repo = git.join("neurosima");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(repo.join("src")).unwrap();
        let own = repo.join(".git/worktrees/wf_1");
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("HEAD"), "ref: refs/heads/wf_1\n").unwrap();
        fs::write(own.join("commondir"), "../..\n").unwrap();
        let linked = repo.join(".claude/worktrees/wf_1");
        fs::create_dir_all(&linked).unwrap();
        fs::write(linked.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
        fs::create_dir_all(git.join("notes")).unwrap();
        let text = |p: &Path| p.display().to_string();
        let folders = [("in-repo", repo.join("src")), ("in-worktree", linked.clone()), ("plain", git.join("notes"))];
        for (id, cwd) in folders {
            write(&home, ".claude", &text(&cwd), id, &transcript(&text(&cwd), id, &[]));
        }
        let found = list(&home, std::slice::from_ref(&git), 10);
        let repo_of = |id: &str| {
            let conversation = found.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("{id} in {found:?}"));
            conversation.repo.clone().map(|r| (r.root.0, r.worktree.0, r.branch))
        };
        assert_eq!(repo_of("in-repo"), Some((repo.clone(), repo.clone(), None)), "its checkout, no branch");
        assert_eq!(repo_of("in-worktree"), Some((repo.clone(), linked, None)), "a worktree of it, by its root");
        assert_eq!(repo_of("plain"), None, "in no repository");
    }

    /// D351: a worktree's last conversation is its own folder's, from any
    /// account — not its siblings'.
    #[test]
    fn a_folder_was_last_used_when_its_newest_transcript_was_written() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        assert_eq!(last_used(home, Path::new("/w/app")), None);
        let old = write(home, ".claude", "/w/app", "one", &transcript("/w/app", "first", &[]));
        let new = write(home, ".claude-b", "/w/app", "two", &transcript("/w/app", "later", &[]));
        write(home, ".claude", "/w/app-fix", "beside", &transcript("/w/app-fix", "beside", &[]));
        let at = |secs: u64| UNIX_EPOCH + std::time::Duration::from_secs(secs);
        File::options().write(true).open(&old).unwrap().set_modified(at(1_000)).unwrap();
        File::options().write(true).open(&new).unwrap().set_modified(at(2_000)).unwrap();
        let beside = home.join(".claude/projects").join(spelled(Path::new("/w/app-fix"))).join("beside.jsonl");
        File::options().write(true).open(&beside).unwrap().set_modified(at(9_000)).unwrap();
        assert_eq!(last_used(home, Path::new("/w/app")), Some(2_000));
    }
}
