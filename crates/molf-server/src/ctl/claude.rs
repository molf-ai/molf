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
    time::{Duration, Instant, SystemTime},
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
#[cfg(test)]
pub fn last_message(transcript: &str) -> Option<Message> {
    read(transcript).last
}

/// What a transcript says of its last turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// The last assistant message with text (`last_message`).
    pub last: Option<Message>,
    /// It answers the person's last prompt: no prompt came after it.
    pub answered: bool,
}

/// A line the person wrote to the agent: a prompt, as opposed to a tool's
/// result, which Claude Code writes as the user's too, and to what it
/// writes in the person's name without asking the model anything — a
/// local command and its output, a caveat, a compacted summary, the note
/// of an interruption. Only a prompt waits for an answer.
fn is_prompt(entry: &Value) -> bool {
    const LOCAL: &[&str] = &[
        "<command-name>",
        "<command-message>",
        "<local-command-",
        "<bash-input>",
        "<bash-stdout>",
        "<bash-stderr>",
        "[Request interrupted",
    ];
    if entry["type"] != "user"
        || entry["isSidechain"] == true
        || entry["isMeta"] == true
        || entry["isCompactSummary"] == true
        || entry["isVisibleInTranscriptOnly"] == true
    {
        return false;
    }
    let content = &entry["message"]["content"];
    let texts: Vec<&str> = match content.as_str() {
        Some(text) => vec![text],
        None => content
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect(),
    };
    texts.iter().any(|text| {
        let text = text.trim_start();
        !text.is_empty() && !LOCAL.iter().any(|local| text.starts_with(local))
    })
}

/// The last assistant message, and whether a prompt came after it.
pub fn read(transcript: &str) -> Reading {
    let mut last: Option<(Option<String>, Message)> = None;
    let mut answered = false;
    for line in transcript.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else { continue };
        if is_prompt(&entry) {
            answered = false;
            continue;
        }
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
        answered = true;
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
    Reading { last: last.map(|(_, message)| message), answered }
}

/// How often a transcript is read again while its answer is awaited.
const POLL: Duration = Duration::from_millis(100);

/// Why no transcript could be read.
#[derive(Debug)]
pub enum Unread {
    /// None was found.
    Missing,
    /// One was found and could not be read.
    Failed(PathBuf, std::io::Error),
}

/// The transcript `locate` finds, read again until its last prompt has
/// an answer or `wait` is over (D313). Claude Code says its turn is over —
/// the `Stop` hook, the agent idle — before the answer's line is in the
/// file: a script that waited for idle and then asked found no answer, or
/// the one before. Looked for anew each time: a conversation's file
/// appears with its first prompt, and `/clear` starts another.
pub fn read_answered(locate: impl Fn() -> Option<PathBuf>, wait: Duration) -> Result<(PathBuf, Reading), Unread> {
    let until = Instant::now() + wait;
    loop {
        let over = Instant::now() >= until;
        match locate() {
            Some(path) => match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let reading = read(&text);
                    if reading.answered || over {
                        return Ok((path, reading));
                    }
                }
                Err(error) if over => return Err(Unread::Failed(path, error)),
                Err(_) => {}
            },
            None if over => return Err(Unread::Missing),
            None => {}
        }
        std::thread::sleep(POLL.min(until.saturating_duration_since(Instant::now())));
    }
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

    fn prompt(content: &str) -> String {
        format!(r#"{{"type":"user","message":{{"role":"user","content":{content}}}}}"#)
    }

    /// D313: an answer is an assistant message after the last prompt; what
    /// Claude Code writes as the user's without asking the model is no
    /// prompt.
    #[test]
    fn a_prompt_after_the_last_message_leaves_it_unanswered() {
        let answered = [prompt(r#""do it""#), line("m1", r#"{"type":"text","text":"Done."}"#, false)].join("\n");
        assert!(read(&answered).answered);

        let asked_again = [answered.clone(), prompt(r#""and the tests""#)].join("\n");
        let reading = read(&asked_again);
        assert!(!reading.answered, "the new prompt has no answer yet");
        assert_eq!(reading.last.map(|m| m.text).as_deref(), Some("Done."), "the old one is still the last said");
        let in_blocks = [answered.clone(), prompt(r#"[{"type":"text","text":"and the tests"}]"#)].join("\n");
        assert!(!read(&in_blocks).answered);

        for not_asked in [
            prompt(r#"[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]"#),
            prompt(r#""<command-name>/model</command-name>""#),
            prompt(r#""<local-command-stdout>Set model</local-command-stdout>""#),
            prompt(r#"[{"type":"text","text":"[Request interrupted by user]"}]"#),
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"Caveat: …"}}"#.to_string(),
            r#"{"type":"user","isSidechain":true,"message":{"role":"user","content":"a sub-agent's task"}}"#
                .to_string(),
        ] {
            assert!(read(&[answered.clone(), not_asked.clone()].join("\n")).answered, "{not_asked}");
        }
        assert_eq!(read(&prompt(r#""hi""#)), Reading { last: None, answered: false });
    }

    /// D313: the answer that reaches the file a moment after the turn
    /// ended is waited for, up to `wait`, and not a moment past it.
    #[test]
    fn the_answer_is_waited_for_until_it_is_written() {
        use std::io::Write as _;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("c.jsonl");
        std::fs::write(&path, prompt(r#""do it""#) + "\n").unwrap();
        let writer = {
            let path = path.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
                writeln!(file, "{}", line("m1", r#"{"type":"text","text":"Done."}"#, false)).unwrap();
            })
        };
        let began = Instant::now();
        let (found, reading) = read_answered(|| Some(path.clone()), Duration::from_secs(5)).unwrap();
        writer.join().unwrap();
        assert_eq!(found, path);
        assert!(reading.answered);
        assert_eq!(reading.last.map(|m| m.text).as_deref(), Some("Done."));
        assert!(began.elapsed() >= Duration::from_millis(300) && began.elapsed() < Duration::from_secs(3));

        std::fs::write(&path, prompt(r#""again""#) + "\n").unwrap();
        let began = Instant::now();
        let (_, reading) = read_answered(|| Some(path.clone()), Duration::from_millis(250)).unwrap();
        assert!(!reading.answered, "still unanswered when the wait is over");
        assert!(began.elapsed() >= Duration::from_millis(250) && began.elapsed() < Duration::from_secs(2));
        assert!(matches!(read_answered(|| None, Duration::ZERO), Err(Unread::Missing)));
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
