//! Conversations deleted for good (D444): moved, not unlinked, into
//! `<state>/trash/conversations/<seconds>-<id>/`, beside a note of where
//! each file was, so that the window's Undo can put them back; what has lain
//! there longer than [`KEEP`] is emptied at the daemon's start and once a
//! day after.
//!
//! Only Claude Code's, the one agent whose conversations the list shows
//! (S13): its transcript `<config>/projects/<folder>/<id>.jsonl` and the
//! folder of the same id beside it — a subagent's side conversations, what
//! tools wrote out — in every configuration directory `Conversations` lists
//! from. Nothing else is looked for: the rest of what Claude Code keeps of a
//! conversation shows nowhere, and a guess at another program's layout could
//! take a file that is not the conversation's.
//!
//! A session's "Stop and delete" may take one more: the daemon's own
//! folder of Claude Code on OpenRouter (D459), which no list shows — that
//! is what keeps it out of the accounts — but whose session the window
//! offers to stop and delete as any Claude Code's. Its conversation goes
//! to the trash, and back with the Undo, like the others.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use molf_proto::ConversationFailure;
use serde::{Deserialize, Serialize};

use crate::conversations::spelled;

/// How long a deleted conversation can still be put back by hand.
pub const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How often the trash is looked at after the start.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// The note in each entry. Its name has a `.`, which no id the trash
/// takes has: it never meets a file of the conversation.
const NOTE: &str = "origin.json";

/// Where an entry's files were.
#[derive(Debug, Serialize, Deserialize)]
struct Origin {
    id: String,
    files: Vec<Moved>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Moved {
    /// Its name inside the entry: its number, then the name it had.
    name: String,
    /// Where it was.
    from: PathBuf,
}

/// The trash of conversations in the daemon's state directory.
pub fn dir(state: &Path) -> PathBuf {
    state.join("trash").join("conversations")
}

/// An id an agent makes, or a name the trash gave: letters, digits and
/// `-`, and so never a path. The id goes into a file name, and a name the
/// window sends back into a folder's.
pub fn plain(id: &str) -> bool {
    !id.is_empty() && id.len() <= 160 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The configuration directories of Claude Code in `home` that a
/// conversation may be taken from: those `Conversations` lists from.
fn configs(home: &Path) -> Vec<PathBuf> {
    let extra = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    crate::conversations::configs(home, extra).into_iter().map(|(dir, _)| dir).collect()
}

/// The files of conversation `id` of `agent` as `Conversations` named it,
/// with `config` — `None` for the default directory — one it lists from.
pub fn listed(home: &Path, agent: &str, id: &str, config: Option<&Path>) -> Result<Vec<PathBuf>, ConversationFailure> {
    if agent != "claude" || !plain(id) {
        return Err(ConversationFailure::Outside);
    }
    let configs = configs(home);
    if config.is_some_and(|config| !configs.iter().any(|dir| dir == config)) {
        return Err(ConversationFailure::Outside);
    }
    copies(&configs, id)
}

/// The id and the files of the conversation whose transcript an agent's
/// hook named, held to what a listed one is: a transcript of a plain id, in
/// a folder of `projects` of a configuration directory `Conversations`
/// lists from — or of one of the daemon's `own`.
pub fn of_transcript(
    home: &Path,
    own: &[PathBuf],
    transcript: &Path,
) -> Result<(String, Vec<PathBuf>), ConversationFailure> {
    let id = transcript.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default().to_string();
    if !plain(&id) || transcript.extension().is_none_or(|extension| extension != "jsonl") {
        return Err(ConversationFailure::Outside);
    }
    let Some(config) = crate::accounts::account_of(transcript) else { return Err(ConversationFailure::Outside) };
    let mut configs = configs(home);
    configs.extend(own.iter().cloned());
    if !configs.iter().any(|dir| crate::accounts::same_dir(dir, config)) {
        return Err(ConversationFailure::Outside);
    }
    let files = copies(&configs, &id)?;
    Ok((id, files))
}

/// Every copy of conversation `id` under `configs`, each with the folder of
/// its id. A move to another account (D295) leaves the conversation in the
/// account it left as well, and the list shows one of the two by id: the
/// other would take its place in the list, the deleted chat back again.
fn copies(configs: &[PathBuf], id: &str) -> Result<Vec<PathBuf>, ConversationFailure> {
    let name = format!("{id}.jsonl");
    let mut files = Vec::new();
    for dir in configs {
        for folder in fs::read_dir(dir.join("projects")).into_iter().flatten().flatten() {
            // A folder that is a link leads out of the directory.
            if !folder.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let transcript = folder.path().join(&name);
            if fs::symlink_metadata(&transcript).is_ok_and(|meta| meta.is_file()) {
                files.extend(files_of(&transcript));
            }
        }
    }
    match files.is_empty() {
        true => Err(ConversationFailure::NotFound),
        false => Ok(files),
    }
}

/// How far into the folder of a conversation's id a write is looked for:
/// `<id>/subagents/agent-….jsonl`, `<id>/tool-results/…`. A subagent's
/// long run writes there, not in the transcript.
const DEPTH: u32 = 2;

/// Whether anything of `files` — a transcript, the folder of its id and
/// what lies in it [`DEPTH`] levels down — was written at `since` or later.
pub fn written_since(files: &[PathBuf], since: SystemTime) -> bool {
    files.iter().any(|file| written(file, since, DEPTH))
}

fn written(path: &Path, since: SystemTime, depth: u32) -> bool {
    // Not through a link: what it leads to is not the conversation's.
    let Ok(meta) = fs::symlink_metadata(path) else { return false };
    if meta.modified().is_ok_and(|at| at >= since) {
        return true;
    }
    depth > 0
        && meta.is_dir()
        && fs::read_dir(path).into_iter().flatten().flatten().any(|entry| written(&entry.path(), since, depth - 1))
}

/// The folders conversation `files` ran in, spelled as Claude Code names
/// its folders in `projects`: each transcript's own folder there, and the
/// folder its first lines name, as written and with its links resolved —
/// a session's folder is a resolved one.
pub fn ran_in(files: &[PathBuf]) -> Vec<String> {
    let mut folders = Vec::new();
    for transcript in files.iter().filter(|file| file.extension().is_some_and(|extension| extension == "jsonl")) {
        let own = transcript.parent().and_then(Path::file_name);
        folders.extend(own.map(|name| name.to_string_lossy().into_owned()));
        if let Some(cwd) = crate::conversations::folder_of(transcript) {
            folders.extend(molf_platform::system::canonical(&cwd).ok().map(|cwd| spelled(&cwd)));
            folders.push(spelled(&cwd));
        }
    }
    folders.sort();
    folders.dedup();
    folders
}

/// A transcript, and the folder of its id beside it when there is one.
fn files_of(transcript: &Path) -> Vec<PathBuf> {
    let mut files = vec![transcript.to_path_buf()];
    let beside = transcript.with_extension("");
    if fs::symlink_metadata(&beside).is_ok_and(|meta| meta.is_dir()) {
        files.push(beside);
    }
    files
}

fn io_failure(error: io::Error) -> ConversationFailure {
    ConversationFailure::Io { said: error.to_string() }
}

fn seconds(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// A new entry for `id` in `trash`, named for `stamp`: its name and path.
/// Two in one second get a number between, which the stamp is still read
/// before.
fn fresh(trash: &Path, stamp: u64, id: &str) -> io::Result<(String, PathBuf)> {
    for n in 0..100 {
        let name = match n {
            0 => format!("{stamp}-{id}"),
            n => format!("{stamp}-{n}-{id}"),
        };
        let path = trash.join(&name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok((name, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free name in the trash"))
}

/// `files` of conversation `id` into the trash at `trash`, at `now`: all
/// of them or none. The entry's name, which [`restore`] takes.
pub fn put(trash: &Path, id: &str, files: &[PathBuf], now: SystemTime) -> Result<String, ConversationFailure> {
    let mut moved = Vec::new();
    for (n, from) in files.iter().enumerate() {
        let Some(name) = from.file_name().and_then(|name| name.to_str()) else {
            return Err(ConversationFailure::Outside);
        };
        // Numbered: the copies of two accounts have one name.
        moved.push(Moved { name: format!("{n}-{name}"), from: from.clone() });
    }
    let origin = Origin { id: id.to_string(), files: moved };
    fs::create_dir_all(trash).map_err(io_failure)?;
    let (name, entry) = fresh(trash, seconds(now), id).map_err(io_failure)?;
    // The note first: files moved with no note could not find their way
    // back.
    let note = serde_json::to_vec_pretty(&origin).expect("a note serialises");
    if let Err(error) = fs::write(entry.join(NOTE), note) {
        let _ = fs::remove_dir_all(&entry);
        return Err(io_failure(error));
    }
    if let Err(error) = shift(&origin.files, |m| m.from.clone(), |m| entry.join(&m.name)) {
        // Every file that moved has moved back: the entry is empty but for
        // its note. One that could not stays, and so does its note.
        if error.all_back {
            let _ = fs::remove_file(entry.join(NOTE));
            let _ = fs::remove_dir(&entry);
        }
        return Err(io_failure(error.error));
    }
    tracing::info!(conversation = id, entry = name, "conversation moved to the trash");
    Ok(name)
}

/// The conversation in entry `name` of `trash` back where it was: its id.
/// Back only under a configuration directory of Claude Code in `home` or
/// one of the daemon's `own` — the note lies in a folder this user can
/// write — and only where nothing has taken its place.
pub fn restore(home: &Path, own: &[PathBuf], trash: &Path, name: &str) -> Result<String, ConversationFailure> {
    if !plain(name) {
        return Err(ConversationFailure::Outside);
    }
    let entry = trash.join(name);
    let Ok(note) = fs::read(entry.join(NOTE)) else { return Err(ConversationFailure::NotFound) };
    let Ok(origin) = serde_json::from_slice::<Origin>(&note) else { return Err(ConversationFailure::NotFound) };
    let mut configs = configs(home);
    configs.extend(own.iter().cloned());
    for moved in &origin.files {
        // A name of the entry's own for the file it was, which a note
        // cannot make lead out of the entry.
        let file = moved.from.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let named = !file.is_empty()
            && moved
                .name
                .split_once('-')
                .is_some_and(|(n, rest)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && rest == file);
        let walks = moved.from.components().any(|part| matches!(part, std::path::Component::ParentDir));
        let under = configs.iter().any(|dir| moved.from.starts_with(dir.join("projects")));
        if !named || walks || !moved.from.is_absolute() || !under {
            return Err(ConversationFailure::Outside);
        }
        if fs::symlink_metadata(&moved.from).is_ok() {
            return Err(ConversationFailure::Occupied);
        }
    }
    for moved in &origin.files {
        if let Some(folder) = moved.from.parent() {
            fs::create_dir_all(folder).map_err(io_failure)?;
        }
    }
    shift(&origin.files, |m| entry.join(&m.name), |m| m.from.clone()).map_err(|error| io_failure(error.error))?;
    let _ = fs::remove_file(entry.join(NOTE));
    let _ = fs::remove_dir(&entry);
    tracing::info!(conversation = origin.id, entry = name, "conversation back from the trash");
    Ok(origin.id)
}

/// A move of several files that stopped part way.
struct Stopped {
    error: io::Error,
    /// Whether every file that had moved went back.
    all_back: bool,
}

/// Each of `files` from `from` to `to`; on a refusal, those already moved
/// back again.
fn shift(files: &[Moved], from: impl Fn(&Moved) -> PathBuf, to: impl Fn(&Moved) -> PathBuf) -> Result<(), Stopped> {
    for (done, moved) in files.iter().enumerate() {
        if let Err(error) = fs::rename(from(moved), to(moved)) {
            let all_back = files[..done].iter().rev().all(|back| fs::rename(to(back), from(back)).is_ok());
            return Err(Stopped { error, all_back });
        }
    }
    Ok(())
}

/// What has lain in `trash` longer than [`KEEP`] at `now`, out for good:
/// how many entries. The age is the entry's name's, not its files' times:
/// a move keeps those, and a conversation untouched for a year must not go
/// the day it is deleted.
pub fn empty(trash: &Path, now: SystemTime) -> usize {
    let now = seconds(now);
    let mut emptied = 0;
    for entry in fs::read_dir(trash).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stamp) = name.split('-').next().and_then(|stamp| stamp.parse::<u64>().ok()) else { continue };
        // A link here would empty what it leads to.
        if now.saturating_sub(stamp) <= KEEP.as_secs() || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        match fs::remove_dir_all(entry.path()) {
            Ok(()) => emptied += 1,
            Err(error) => tracing::warn!(entry = name, "not emptied from the trash: {error}"),
        }
    }
    emptied
}

/// The trash of `state` emptied of what is old now and once a day after,
/// on a thread of its own.
pub fn keep_emptied(state: &Path) {
    let trash = dir(state);
    let spawned = std::thread::Builder::new().name("trash".into()).spawn(move || {
        loop {
            // Another program's files, as far as their shapes go (D343).
            let emptied = crate::contain::contain("trash", || empty(&trash, SystemTime::now())).unwrap_or(0);
            if emptied > 0 {
                tracing::info!(emptied, "old deleted conversations emptied from the trash");
            }
            std::thread::sleep(EVERY);
        }
    });
    if let Err(error) = spawned {
        tracing::warn!("no thread to empty the trash on: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A home with Claude Code's default directory and a second account,
    /// each with a conversation, and the trash beside them.
    struct Home {
        _temp: tempfile::TempDir,
        home: PathBuf,
        trash: PathBuf,
    }

    fn home() -> Home {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let trash = temp.path().join("state").join("trash").join("conversations");
        Home { _temp: temp, home, trash }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    const DAY: u64 = 24 * 60 * 60;

    /// D444: a delete moves exactly that conversation into the trash — its
    /// transcript, the folder of its id, and the copy a move to another
    /// account left there (D295) — not its neighbour, not another
    /// conversation of the other account; the Undo puts all back as they
    /// were.
    #[test]
    fn a_conversation_goes_to_the_trash_and_comes_back() {
        let Home { home, trash, .. } = home();
        let folder = home.join(".claude/projects/-w-app");
        let transcript = folder.join("one.jsonl");
        write(&transcript, "{\"cwd\":\"/w/app\"}\n");
        write(&folder.join("one/subagents/agent-1.jsonl"), "side\n");
        write(&folder.join("two.jsonl"), "neighbour\n");
        let copy = home.join(".claude-b/projects/-w-app/one.jsonl");
        write(&copy, "left by a move\n");
        let other = home.join(".claude-b/projects/-w-app/three.jsonl");
        write(&other, "the other account's own\n");

        let files = listed(&home, "claude", "one", None).unwrap();
        assert_eq!(files, [transcript.clone(), folder.join("one"), copy.clone()]);
        let name = put(&trash, "one", &files, at(1_000)).unwrap();
        assert_eq!(name, "1000-one");
        assert!(!transcript.exists() && !folder.join("one").exists() && !copy.exists(), "gone from where it was");
        let entry = trash.join(&name);
        assert_eq!(fs::read_to_string(entry.join("0-one.jsonl")).unwrap(), "{\"cwd\":\"/w/app\"}\n");
        assert!(entry.join("1-one/subagents/agent-1.jsonl").is_file());
        assert_eq!(fs::read_to_string(entry.join("2-one.jsonl")).unwrap(), "left by a move\n");
        assert!(folder.join("two.jsonl").is_file() && other.is_file(), "the others stay");
        assert_eq!(listed(&home, "claude", "one", None), Err(ConversationFailure::NotFound), "and is not found again");

        assert_eq!(restore(&home, &[], &trash, &name), Ok("one".to_string()));
        assert_eq!(fs::read_to_string(&transcript).unwrap(), "{\"cwd\":\"/w/app\"}\n");
        assert!(folder.join("one/subagents/agent-1.jsonl").is_file());
        assert_eq!(fs::read_to_string(&copy).unwrap(), "left by a move\n");
        assert!(!entry.exists(), "the entry goes with it");
        assert_eq!(restore(&home, &[], &trash, &name), Err(ConversationFailure::NotFound), "once");

        // Another account's, named by its directory as the list names it.
        let second = home.join(".claude-b");
        assert_eq!(listed(&home, "claude", "three", Some(&second)), Ok(vec![other]));
    }

    /// D444: nothing outside the agent's own folders is taken or put back:
    /// an id that walks, a directory the daemon does not list, an agent it
    /// lists nothing of, a note that names a path elsewhere.
    #[test]
    fn nothing_outside_the_agent_s_folders_is_touched() {
        let Home { home, trash, .. } = home();
        write(&home.join(".claude/projects/-w-app/one.jsonl"), "x\n");
        let elsewhere = home.join("notes/one.jsonl");
        write(&elsewhere, "mine\n");
        for id in ["../../notes/one", "one/..", "", "one.jsonl", "/etc/passwd"] {
            assert_eq!(listed(&home, "claude", id, None), Err(ConversationFailure::Outside), "{id:?}");
        }
        assert_eq!(listed(&home, "claude", "one", Some(&home.join("notes"))), Err(ConversationFailure::Outside));
        assert_eq!(listed(&home, "codex", "one", None), Err(ConversationFailure::Outside));
        assert_eq!(of_transcript(&home, &[], &elsewhere), Err(ConversationFailure::Outside), "a hook's path elsewhere");
        let held = home.join(".claude/projects/-w-app/one.jsonl");
        assert_eq!(of_transcript(&home, &[], &held), Ok(("one".to_string(), vec![held.clone()])));

        // A note changed to lead elsewhere: nothing goes there.
        let name = put(&trash, "one", std::slice::from_ref(&held), at(5)).unwrap();
        for moved in [
            Moved { name: "0-one.jsonl".into(), from: elsewhere.clone() },
            Moved { name: "../../../notes/one.jsonl".into(), from: held.clone() },
        ] {
            let note = Origin { id: "one".into(), files: vec![moved] };
            fs::write(trash.join(&name).join(NOTE), serde_json::to_vec(&note).unwrap()).unwrap();
            assert_eq!(restore(&home, &[], &trash, &name), Err(ConversationFailure::Outside));
        }
        assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "mine\n");
        assert!(!held.exists());
        for name in ["../escape", "5-one/../../x", ""] {
            assert_eq!(restore(&home, &[], &trash, name), Err(ConversationFailure::Outside), "{name:?}");
        }
    }

    /// D459: the daemon's own folder of OpenRouter is no account and no
    /// list shows it, but a session's "Stop and delete" takes its
    /// conversation, and the Undo puts it back; without it, it is outside.
    #[test]
    fn a_conversation_in_the_daemon_s_own_folder_goes_by_its_session() {
        let Home { home, trash, .. } = home();
        let own = home.join("state/openrouter/claude");
        let transcript = own.join("projects/-w-app/one.jsonl");
        write(&transcript, "x\n");
        write(&own.join("projects/-w-app/one/tool-results/r.txt"), "y\n");
        assert_eq!(of_transcript(&home, &[], &transcript), Err(ConversationFailure::Outside));
        assert_eq!(listed(&home, "claude", "one", Some(&own)), Err(ConversationFailure::Outside), "listed nowhere");
        let owns = [own.clone()];
        let (id, files) = of_transcript(&home, &owns, &transcript).unwrap();
        assert_eq!((id.as_str(), files.clone()), ("one", vec![transcript.clone(), own.join("projects/-w-app/one")]));
        let name = put(&trash, &id, &files, at(5)).unwrap();
        assert!(!transcript.exists());
        assert_eq!(restore(&home, &[], &trash, &name), Err(ConversationFailure::Outside));
        assert_eq!(restore(&home, &owns, &trash, &name), Ok("one".to_string()));
        assert!(transcript.is_file() && own.join("projects/-w-app/one/tool-results/r.txt").is_file());
    }

    /// D444: the Undo does not overwrite what took the conversation's place.
    #[test]
    fn a_conversation_does_not_come_back_over_another_file() {
        let Home { home, trash, .. } = home();
        let transcript = home.join(".claude/projects/-w-app/one.jsonl");
        write(&transcript, "old\n");
        let name = put(&trash, "one", std::slice::from_ref(&transcript), at(5)).unwrap();
        write(&transcript, "new\n");
        assert_eq!(restore(&home, &[], &trash, &name), Err(ConversationFailure::Occupied));
        assert_eq!(fs::read_to_string(&transcript).unwrap(), "new\n");
        assert!(trash.join(&name).join("0-one.jsonl").is_file(), "still in the trash");
    }

    /// `path`, file or folder, last written at `when`. Unix only: Windows
    /// opens no folder as a file.
    #[cfg(unix)]
    fn stamp(path: &Path, when: SystemTime) {
        fs::File::open(path).unwrap().set_modified(when).unwrap();
    }

    /// D444: a write to a conversation since a moment is seen in its
    /// transcript, and in the folder of its id — a subagent's file two
    /// levels down; one before it is not.
    #[cfg(unix)]
    #[test]
    fn a_write_to_a_conversation_is_seen_wherever_it_lies() {
        let Home { home, .. } = home();
        let folder = home.join(".claude/projects/-w-app");
        let transcript = folder.join("one.jsonl");
        let side = folder.join("one/subagents/agent-1.jsonl");
        write(&transcript, "x\n");
        write(&side, "side\n");
        let files = [transcript.clone(), folder.join("one")];
        let all = [&transcript, &side, &folder.join("one/subagents"), &folder.join("one")];
        for path in all {
            stamp(path, at(1_000));
        }
        assert!(!written_since(&files, at(2_000)), "quiet since");
        assert!(written_since(&files, at(1_000)), "written at that second");
        stamp(&transcript, at(3_000));
        assert!(written_since(&files, at(2_000)), "the transcript");
        stamp(&transcript, at(1_000));
        stamp(&side, at(3_000));
        assert!(written_since(&files, at(2_000)), "a subagent's, in the folder of its id");
        assert!(!written_since(&[home.join("none.jsonl")], at(0)), "no file, no write");
    }

    /// D444: a conversation ran in the folder of `projects` it lies in, and
    /// in the folder its lines name, as written and resolved.
    #[cfg(unix)]
    #[test]
    fn a_conversation_ran_in_its_folder_as_written_and_resolved() {
        let Home { home, .. } = home();
        let real = home.join("real");
        fs::create_dir_all(&real).unwrap();
        let link = home.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let transcript = home.join(".claude/projects/-moved/one.jsonl");
        let line = serde_json::json!({ "type": "user", "cwd": link, "message": { "role": "user", "content": "hi" } });
        write(&transcript, &format!("{line}\n"));
        fs::create_dir_all(transcript.with_extension("")).unwrap();
        let resolved = spelled(&molf_platform::system::canonical(&real).unwrap());
        let mut expected = vec!["-moved".to_string(), spelled(&link), resolved];
        expected.sort();
        assert_eq!(ran_in(&[transcript.clone(), transcript.with_extension("")]), expected);
    }

    /// D444: what has lain in the trash thirty days is emptied, what is
    /// younger stays; two deletes of one id in one second both keep theirs.
    #[test]
    fn the_trash_is_emptied_after_thirty_days() {
        let Home { home, trash, .. } = home();
        let transcript = home.join(".claude/projects/-w-app/one.jsonl");
        let mut names = Vec::new();
        for day in [0, 0, 20] {
            write(&transcript, "x\n");
            names.push(put(&trash, "one", std::slice::from_ref(&transcript), at(day * DAY + 100)).unwrap());
        }
        assert_eq!(names, ["100-one", "100-1-one", format!("{}-one", 20 * DAY + 100).as_str()]);
        fs::create_dir_all(trash.join("not-ours")).unwrap();

        assert_eq!(empty(&trash, at(30 * DAY + 100)), 0, "thirty days to the second: not yet");
        assert_eq!(empty(&trash, at(31 * DAY)), 2);
        assert!(!trash.join("100-one").exists() && !trash.join("100-1-one").exists());
        assert!(trash.join(&names[2]).is_dir(), "twenty days old stays");
        assert!(trash.join("not-ours").is_dir(), "a name with no time is left alone");
        assert_eq!(empty(&home.join("no-trash-yet"), at(0)), 0);
    }
}
