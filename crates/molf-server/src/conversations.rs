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
    collections::HashMap,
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
/// Transcripts read per folder at most, for `limit` that are under it: the
/// spelling of a folder also matches its siblings (`app` and `app-fix`).
const READ_PER_ANSWER: usize = 4;

/// Claude Code's spelling of a folder as a directory name.
fn spelled(folder: &Path) -> String {
    folder.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// Every configuration directory of Claude Code in `home` that has
/// transcripts, the default one first; `None` names the default.
fn configs(home: &Path, extra: Option<PathBuf>) -> Vec<(PathBuf, Option<PathBuf>)> {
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

/// The folder a transcript ran in and its title: the name the person gave
/// it, else the latest Claude gave it, else its first prompt. `None` for a
/// conversation with nothing said in it.
pub(crate) fn read(path: &Path) -> Option<(PathBuf, String)> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let head = lines_at(&mut file, 0, HEAD, size);
    let tail =
        if size > HEAD { lines_at(&mut file, size.saturating_sub(TAIL).max(HEAD), TAIL, size) } else { Vec::new() };
    let parsed =
        |lines: &[String]| -> Vec<Value> { lines.iter().filter_map(|l| serde_json::from_str(l).ok()).collect() };
    let (head, tail) = (parsed(&head), parsed(&tail));
    let cwd = head.iter().find_map(|line| line.get("cwd")?.as_str()).map(PathBuf::from)?;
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
    Some((cwd, shortened(&title)))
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

/// The repository `cwd` is in now, as a session's is found (D441): what
/// the window files a conversation by, so that one of a repository nested
/// in a project's folder does not land under that project. Found once per
/// folder in a listing — many conversations ran in one folder, and the
/// walk up reads a few small files at every level. Without the branch:
/// today's is not the one the conversation ran on.
fn repo_of(cwd: &Path, known: &mut HashMap<PathBuf, Option<Repo>>) -> Option<Repo> {
    known
        .entry(cwd.to_path_buf())
        .or_insert_with(|| crate::repo::resolve(cwd).map(|repo| Repo { branch: None, ..repo }))
        .clone()
}

/// The conversations that ran in each of `folders` or inside it, newest
/// first, at most `limit` per folder, none twice; each with the repository
/// its folder is in.
pub fn list(home: &Path, folders: &[PathBuf], limit: usize) -> Vec<Conversation> {
    let configs = configs(home, std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from));
    let mut found: Vec<Conversation> = Vec::new();
    let mut repos: HashMap<PathBuf, Option<Repo>> = HashMap::new();
    for folder in folders.iter().filter(|f| f.is_absolute()) {
        let mut taken = 0;
        for candidate in candidates(&configs, folder).into_iter().take(limit * READ_PER_ANSWER) {
            if taken == limit {
                break;
            }
            let Some(id) = candidate.path.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
            if found.iter().any(|c| c.id == id) {
                taken += 1;
                continue;
            }
            let Some((cwd, title)) = read(&candidate.path) else { continue };
            if !cwd.starts_with(folder) {
                continue;
            }
            taken += 1;
            let repo = repo_of(&cwd, &mut repos);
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
        write(home, ".claude", "/w/app", "one", &transcript("/w/app", "first", &[]));
        write(home, ".claude", "/w/app/src", "two", &transcript("/w/app/src", "inside", &[]));
        write(home, ".claude", "/w/app-fix", "sibling", &transcript("/w/app-fix", "beside", &[]));
        write(home, ".claude", "/w/app", "agent-123", &transcript("/w/app", "a subagent", &[]));
        write(home, ".claude-secondary", "/w/app", "three", &transcript("/w/app", "other account", &[]));
        let found = list(home, &[PathBuf::from("/w/app")], 10);
        let mut ids: Vec<&str> = found.iter().map(|c| c.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["one", "three", "two"], "inside it, not beside it; no subagent");
        let secondary = found.iter().find(|c| c.id == "three").unwrap();
        assert_eq!(secondary.config_dir, Some(WirePath::new(home.join(".claude-secondary"))));
        assert_eq!(found.iter().find(|c| c.id == "one").unwrap().config_dir, None, "the default needs no setting");

        let both = list(home, &[PathBuf::from("/w/app"), PathBuf::from("/w/app-fix")], 1);
        assert_eq!(both.len(), 2, "one per folder: {both:?}");
        assert!(both.iter().any(|c| c.id == "sibling"));
        assert!(list(home, &[PathBuf::from("relative")], 5).is_empty());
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
