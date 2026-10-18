//! What Claude Code last said in a session, from its transcript: the
//! JSON-lines file it appends every message to. The screen holds the same
//! words wrapped, cut by the window's width and mixed with the interface;
//! the transcript holds them whole.
//!
//! Which transcript is a session's is what the `SessionStart` hook says
//! (`transcript_path`); until the daemon passes that on, it is looked for
//! where Claude Code keeps them — `<config>/projects/<cwd with every
//! character but letters and digits made "-">/<conversation>.jsonl` — and
//! the newest one written since the session started is taken. Two Claudes in
//! one folder at once are then told apart by nothing but the time.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde_json::Value;

/// Claude Code's folder name for a working directory.
pub fn slug(cwd: &Path) -> String {
    cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// Where Claude Code keeps its state: `CLAUDE_CONFIG_DIR` when set, and
/// every `~/.claude*` folder — the owner runs several accounts side by side
/// (`~/.claude-secondary`), and a session may run any of them.
pub fn config_dirs(home: Option<&Path>, configured: Option<PathBuf>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = configured.into_iter().collect();
    if let Some(home) = home
        && let Ok(entries) = std::fs::read_dir(home)
    {
        let mut found: Vec<PathBuf> = entries
            .map_while(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".claude"))
            .map(|entry| entry.path())
            .filter(|path| path.join("projects").is_dir())
            .collect();
        found.sort();
        dirs.extend(found);
    }
    dirs.dedup();
    dirs
}

/// The newest transcript of `cwd` among `configs`, written at or after
/// `since` when that is known.
pub fn find(cwd: &Path, configs: &[PathBuf], since: Option<SystemTime>) -> Option<PathBuf> {
    let slug = slug(cwd);
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for config in configs {
        let Ok(entries) = std::fs::read_dir(config.join("projects").join(&slug)) else { continue };
        for entry in entries.map_while(Result::ok) {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "jsonl") {
                continue;
            }
            let Ok(written) = entry.metadata().and_then(|meta| meta.modified()) else { continue };
            if since.is_some_and(|since| written < since) {
                continue;
            }
            if newest.as_ref().is_none_or(|(at, _)| written > *at) {
                newest = Some((written, path));
            }
        }
    }
    newest.map(|(_, path)| path)
}

/// The last thing the assistant said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    /// The transcript's `timestamp`, as written.
    pub at: Option<String>,
    /// Claude Code's id of the conversation.
    pub conversation: Option<String>,
}

/// The last assistant message with text in a transcript. Claude Code writes
/// one line per block of a message, all with the message's `id`: blocks of
/// one message are joined, and a message of tool calls alone is passed over.
/// A sub-agent's lines (`isSidechain`) are its own conversation, not the
/// answer.
pub fn last_message(transcript: &str) -> Option<Message> {
    let mut last: Option<(Option<String>, Message)> = None;
    for line in transcript.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else { continue };
        if entry["type"] != "assistant" || entry["isSidechain"] == true {
            continue;
        }
        let message = &entry["message"];
        let texts: Vec<&str> = message["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .filter(|text| !text.trim().is_empty())
            .collect();
        if texts.is_empty() {
            continue;
        }
        let id = message["id"].as_str().map(str::to_string);
        match &mut last {
            Some((last_id, same)) if id.is_some() && *last_id == id => {
                same.text.push_str("\n\n");
                same.text.push_str(&texts.join("\n\n"));
            }
            _ => {
                let at = entry["timestamp"].as_str().map(str::to_string);
                let conversation = entry["sessionId"].as_str().map(str::to_string);
                last = Some((id, Message { text: texts.join("\n\n"), at, conversation }));
            }
        }
    }
    last.map(|(_, message)| message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_named_as_claude_code_names_it() {
        assert_eq!(slug(Path::new("/tmp/x/it's live/work dir")), "-tmp-x-it-s-live-work-dir");
        assert_eq!(slug(Path::new("/home/u/Git/golove-frontend")), "-home-u-Git-golove-frontend");
    }

    fn line(id: &str, blocks: &str, sidechain: bool) -> String {
        format!(
            r#"{{"type":"assistant","isSidechain":{sidechain},"sessionId":"c1","timestamp":"t-{id}","message":{{"id":"{id}","role":"assistant","content":[{blocks}]}}}}"#
        )
    }

    #[test]
    fn the_last_message_with_text_is_whole() {
        let transcript = [
            r#"{"type":"user","message":{"role":"user","content":"do it"}}"#.to_string(),
            line("m1", r#"{"type":"text","text":"Looking."}"#, false),
            line("m1", r#"{"type":"tool_use","name":"Bash","input":{}}"#, false),
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result"}]}}"#.to_string(),
            line("m2", r#"{"type":"thinking","thinking":"hm"}"#, false),
            line("m2", r#"{"type":"text","text":"Done: the modal is gone."}"#, false),
            line("m2", r#"{"type":"text","text":"Tests pass."}"#, false),
            line("s1", r#"{"type":"text","text":"a sub-agent's report"}"#, true),
            line("m3", r#"{"type":"tool_use","name":"Read","input":{}}"#, false),
            "not json".to_string(),
        ]
        .join("\n");
        assert_eq!(
            last_message(&transcript),
            Some(Message {
                text: "Done: the modal is gone.\n\nTests pass.".into(),
                at: Some("t-m2".into()),
                conversation: Some("c1".into())
            })
        );
        assert_eq!(last_message(r#"{"type":"user","message":{"content":"hi"}}"#), None);
    }

    #[test]
    fn the_newest_transcript_since_the_start_is_found_in_any_config() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let cwd = Path::new("/w/shop");
        let write = |config: &str, name: &str| {
            let dir = home.join(config).join("projects").join(slug(cwd));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(name);
            std::fs::write(&path, "{}\n").unwrap();
            path
        };
        let old = write(".claude", "old.jsonl");
        std::thread::sleep(std::time::Duration::from_millis(20));
        let since = SystemTime::now();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let new = write(".claude-secondary", "new.jsonl");
        write(".claude", "notes.txt");
        std::fs::create_dir_all(home.join(".claude-empty")).unwrap();

        let configs = config_dirs(Some(home), None);
        assert_eq!(configs, [home.join(".claude"), home.join(".claude-secondary")]);
        assert_eq!(find(cwd, &configs, None), Some(new.clone()));
        assert_eq!(find(cwd, &configs, Some(since)), Some(new));
        assert_eq!(find(cwd, &[home.join(".claude")], Some(since)), None, "older than the session");
        assert_eq!(find(cwd, &[home.join(".claude")], None), Some(old));
        assert_eq!(find(Path::new("/elsewhere"), &configs, None), None);
    }
}
