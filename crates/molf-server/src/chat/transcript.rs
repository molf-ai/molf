//! Claude Code's transcript, one JSONL line at a time, into chat items
//! (D292).
//!
//! The file is the CLI's own record of the conversation: `transcript_path`
//! of its hooks, under whichever `CLAUDE_CONFIG_DIR` the run uses. Its
//! format is not documented and changes between releases, so this reader
//! is tolerant by construction: a line it does not understand, a kind it
//! has not heard of, a field missing — each is nothing, never an error.
//! What it was written against: Claude Code 2.1.185–2.1.302, the shapes of
//! their lines (not their contents) surveyed on 2026-10-18 and 2026-10-19.
//!
//! What a line can be, and what becomes of it:
//!
//! - `user` with text: the person's message — unless `isMeta` (the CLI's
//!   own text sent as the user's: a skill, a caveat), `isSidechain` (a
//!   subagent's conversation), or `isCompactSummary` (the summary that
//!   replaces a compacted conversation). Since about 2.1.266 a line says who
//!   wrote it in `origin.kind`: `human` is the person, anything else the
//!   CLI speaking for them — a background task that came back
//!   (`task-notification`), another session (`peer`), a turn continued on
//!   its own — and is never the person's message (D360). Older lines have
//!   no `origin`, and are read by their wrappers alone. Slash commands come
//!   wrapped in `<command-name>` tags, their output in
//!   `<local-command-stdout>`, `!` commands in `<bash-input>`/`<bash-stdout>`;
//!   an interruption is the text `[Request interrupted by user…]`; text the
//!   person pasted is wrapped in `<pasted_content id="…">`, and pictures are
//!   `image` blocks beside the text that names them `[Image #N]`.
//! - `user` with `tool_result` blocks: what tools gave back.
//! - `assistant`: one content block per line — `text`, `tool_use`,
//!   `thinking` — under one message id; `isApiErrorMessage` marks a failed
//!   request.
//! - `system` with `subtype: local_command`: a slash command and its output
//!   in newer releases; `compact_boundary`: a compaction; `informational`
//!   and `model_refusal_fallback`: the CLI telling the person something.
//! - `attachment` of type `queued_command`: a message typed while the agent
//!   worked, handed to it mid-turn; of type `model`: which model the
//!   conversation runs on, with its product name.
//! - `permission-mode`: the mode, for the live part.
//! - Everything else — hook results, reminders, file history, titles, cost,
//!   retries, recaps — is the CLI's bookkeeping.

use molf_proto::{ChatItem, ChatLine, LineMark, NoteKind};
use serde_json::Value;

/// How much of a tool's output an item carries.
pub const RESULT_CHARS: usize = 4000;
/// How much of one text an item carries: a pasted log is not worth more.
pub const TEXT_CHARS: usize = 32_000;
const SUMMARY_CHARS: usize = 160;
/// The one line of a background task's news, or of the CLI's notice.
const NOTICE_CHARS: usize = 400;
/// Lines of a tool's input in its detail.
const DETAIL_LINES: usize = 60;
const DETAIL_LINE_CHARS: usize = 400;

/// What one line of the transcript says.
#[derive(Debug, Default, PartialEq)]
pub struct Line {
    /// The record's own id: the same line read twice — a resumed
    /// conversation copies its history — is the same item.
    pub uuid: Option<String>,
    pub items: Vec<ChatItem>,
    /// The model that wrote an answer, or that the conversation was set to.
    pub model: Option<String>,
    /// The model's product name, where the CLI wrote one down (`Opus 5.5`).
    pub model_name: Option<String>,
    /// The permission mode, when the line is about it.
    pub mode: Option<String>,
}

/// Who wrote a `user` line, as far as the line says.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// `origin.kind` is `human`: whatever the text looks like, the person
    /// wrote it.
    Human,
    /// No `origin` (older releases): the wrappers alone tell.
    Unsaid,
}

/// One line of the file. Anything but a JSON object is nothing.
pub fn read(line: &str) -> Line {
    let Ok(value) = serde_json::from_str::<Value>(line) else { return Line::default() };
    let field = |name: &str| value.get(name).and_then(Value::as_str);
    let flag = |name: &str| value.get(name).and_then(Value::as_bool).unwrap_or(false);
    let uuid = field("uuid").map(str::to_string);
    if flag("isSidechain") {
        return Line { uuid, ..Line::default() };
    }
    let mut line = Line { uuid, ..Line::default() };
    match field("type") {
        Some("user") if !flag("isMeta") && !flag("isCompactSummary") => {
            let content = value.get("message").and_then(|m| m.get("content"));
            match value.get("origin").and_then(|o| o.get("kind")).and_then(Value::as_str) {
                None => line.items = user(content, Origin::Unsaid),
                Some("human") => line.items = user(content, Origin::Human),
                Some("task-notification") => line.items = vec![task(&texts(content).join("\n"))],
                // The CLI speaking for the person in a way not foreseen
                // here: never their message. Its kind is a word of the
                // CLI's; what it said is not logged.
                Some(kind) => tracing::debug!(kind = cut(kind, 40), "user line of another origin left out"),
            }
        }
        Some("assistant") => {
            let message = value.get("message");
            line.model = message.and_then(|m| m.get("model")).and_then(Value::as_str).map(str::to_string);
            // A synthetic message carries no real model.
            if line.model.as_deref() == Some("<synthetic>") {
                line.model = None;
            }
            let content = message.and_then(|m| m.get("content"));
            line.items = if flag("isApiErrorMessage") {
                let text = texts(content).join("\n");
                vec![note(NoteKind::Error, cut(&text, TEXT_CHARS))]
            } else {
                assistant(content)
            };
        }
        Some("system") => match field("subtype") {
            Some("local_command") => line.items = tagged(field("content").unwrap_or_default(), Origin::Unsaid, 0),
            Some("compact_boundary") => line.items = vec![note(NoteKind::Compacted, String::new())],
            // The CLI's own words to the person — a notice, a warning, the
            // switch to another model after a refusal. Retries of a failed
            // request (`api_error`), hook summaries, turn timings and the
            // recap after a pause stay its bookkeeping.
            Some("informational" | "model_refusal_fallback") => {
                let text = field("content").unwrap_or_default();
                if !text.trim().is_empty() {
                    line.items = vec![notice(text)];
                }
            }
            _ => {}
        },
        Some("attachment") => {
            let attachment = value.get("attachment");
            let text = |name: &str| attachment.and_then(|a| a.get(name)).and_then(Value::as_str);
            match text("type") {
                Some("queued_command")
                    if text("commandMode").is_none_or(|mode| mode == "prompt")
                        && let Some(prompt) = text("prompt").filter(|p| !p.trim().is_empty()) =>
                {
                    line.items = vec![ChatItem::User { text: cut(prompt, TEXT_CHARS), images: 0 }];
                }
                // Which model the conversation runs on, said at its start
                // and after every `/model`: its id, and the product name
                // the CLI shows for it.
                Some("model") => {
                    let identity = attachment.and_then(|a| a.get("identity"));
                    let name = |name: &str| {
                        identity
                            .and_then(|i| i.get(name))
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| cut(s.trim(), SUMMARY_CHARS))
                    };
                    line.model = name("modelId");
                    line.model_name = line.model.as_ref().and(name("marketingName"));
                }
                _ => {}
            }
        }
        Some("permission-mode") => line.mode = field("permissionMode").map(str::to_string),
        _ => {}
    }
    line
}

fn note(note: NoteKind, text: String) -> ChatItem {
    ChatItem::Note { note, text, detail: String::new() }
}

/// A user record: the person's text, or tools' results.
fn user(content: Option<&Value>, origin: Origin) -> Vec<ChatItem> {
    match content {
        Some(Value::String(text)) => tagged(text, origin, 0),
        Some(Value::Array(blocks)) => {
            let mut items = Vec::new();
            let mut text = Vec::new();
            let mut images = 0u32;
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => text.extend(block.get("text").and_then(Value::as_str)),
                    Some("image") => images = images.saturating_add(1),
                    Some("tool_result") => {
                        let id = block.get("tool_use_id").and_then(Value::as_str).unwrap_or_default();
                        let output = match block.get("content") {
                            Some(Value::String(text)) => text.clone(),
                            content @ Some(Value::Array(_)) => texts(content).join("\n"),
                            _ => String::new(),
                        };
                        let error = block.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                        items.push(ChatItem::Result { id: id.to_string(), text: cut(&output, RESULT_CHARS), error });
                    }
                    _ => {}
                }
            }
            if !text.is_empty() || images > 0 {
                let mut said = tagged(&text.join("\n"), origin, images);
                said.append(&mut items);
                return said;
            }
            items
        }
        _ => Vec::new(),
    }
}

/// The text blocks of a content array.
fn texts(content: Option<&Value>) -> Vec<&str> {
    match content {
        Some(Value::String(text)) => vec![text.as_str()],
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect(),
        _ => Vec::new(),
    }
}

fn assistant(content: Option<&Value>) -> Vec<ChatItem> {
    let Some(Value::Array(blocks)) = content else {
        return texts(content).into_iter().map(|text| ChatItem::Assistant { text: cut(text, TEXT_CHARS) }).collect();
    };
    blocks
        .iter()
        .filter_map(|block| {
            let text = |name: &str| block.get(name).and_then(Value::as_str).unwrap_or_default();
            match block.get("type").and_then(Value::as_str)? {
                "text" if !text("text").trim().is_empty() => {
                    Some(ChatItem::Assistant { text: cut(text("text"), TEXT_CHARS) })
                }
                // A redacted or empty thought is nothing to show.
                "thinking" if !text("thinking").trim().is_empty() => {
                    Some(ChatItem::Thinking { text: cut(text("thinking"), TEXT_CHARS) })
                }
                "tool_use" => {
                    let name = text("name");
                    let input = block.get("input").unwrap_or(&Value::Null);
                    Some(ChatItem::Tool {
                        id: text("id").to_string(),
                        name: name.to_string(),
                        summary: summary(name, input),
                        detail: detail(name, input),
                    })
                }
                _ => None,
            }
        })
        .collect()
}

/// The person's text, read for the CLI's wrappers: a slash command, its
/// output, a `!` command, an interruption, a background task's news. Plain
/// text is the message, with `images` pictures beside it.
fn tagged(text: &str, origin: Origin, images: u32) -> Vec<ChatItem> {
    // What the CLI adds to a message for the model's eyes only.
    let text = strip(&strip(text, "system-reminder"), "user-prompt-submit-hook");
    let text = unwrap_pasted(&text);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        // A picture sent without a word is still a message.
        return if images > 0 { vec![ChatItem::User { text: String::new(), images }] } else { Vec::new() };
    }
    if trimmed.starts_with("<local-command-caveat>") {
        return Vec::new();
    }
    if trimmed.starts_with("[Request interrupted by user") {
        return vec![note(NoteKind::Interrupted, String::new())];
    }
    // Before `origin` existed this tag was the only sign; with it, the line
    // never reaches here (`read`), and a person's message that happens to
    // start so is theirs.
    if origin == Origin::Unsaid && trimmed.starts_with("<task-notification>") {
        return vec![task(trimmed)];
    }
    if trimmed.starts_with("<command-")
        && let Some(name) = inside(trimmed, "command-name")
    {
        let args = inside(trimmed, "command-args").unwrap_or_default();
        let command =
            if args.trim().is_empty() { name.trim().to_string() } else { format!("{} {}", name.trim(), args.trim()) };
        return vec![note(NoteKind::Command, cut(&command, TEXT_CHARS))];
    }
    if trimmed.starts_with("<bash-input>")
        && let Some(command) = inside(trimmed, "bash-input")
    {
        return vec![note(NoteKind::Command, cut(&format!("!{}", command.trim()), TEXT_CHARS))];
    }
    if trimmed.starts_with("<local-command-") || trimmed.starts_with("<bash-") {
        let outputs: Vec<&str> = ["local-command-stdout", "local-command-stderr", "bash-stdout", "bash-stderr"]
            .into_iter()
            .filter_map(|tag| inside(trimmed, tag))
            .filter(|out| !out.trim().is_empty())
            .collect();
        if outputs.is_empty() {
            return Vec::new();
        }
        let output = plain(&outputs.join("\n"));
        return vec![note(NoteKind::Output, cut(output.trim(), RESULT_CHARS))];
    }
    vec![ChatItem::User { text: cut(trimmed, TEXT_CHARS), images }]
}

/// A background task that came back (`<task-notification>`): how it ended,
/// its one-line summary, and what it left — its result, or the CLI's note
/// on it. Read tag by tag, so a field gone or added changes nothing else.
fn task(text: &str) -> ChatItem {
    let field = |tag: &str| inside(text, tag).map(|found| plain(found).trim().to_string()).filter(|s| !s.is_empty());
    let note = match field("status").as_deref() {
        Some("completed") => NoteKind::TaskDone,
        Some("failed") => NoteKind::TaskFailed,
        Some("killed" | "stopped") => NoteKind::TaskStopped,
        _ => NoteKind::Task,
    };
    let summary = field("summary").unwrap_or_default();
    let detail = [field("result"), field("note")].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
    ChatItem::Note {
        note,
        text: cut(summary.lines().next().unwrap_or_default(), NOTICE_CHARS),
        detail: cut(&detail, RESULT_CHARS),
    }
}

/// The CLI's own words as a notice: the first line to show, the rest under
/// it.
fn notice(text: &str) -> ChatItem {
    let text = plain(text);
    let text = text.trim();
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    ChatItem::Note {
        note: NoteKind::Notice,
        text: cut(first.trim(), NOTICE_CHARS),
        detail: cut(rest.trim(), RESULT_CHARS),
    }
}

/// The person's text with the CLI's wrappers around what they pasted
/// (`<pasted_content id="1">…</pasted_content id="1">`) taken off: the
/// terminal showed it as a placeholder, the chat shows what it was.
fn unwrap_pasted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let open = rest.find("<pasted_content");
        let close = rest.find("</pasted_content");
        let Some(at) = [open, close].into_iter().flatten().min() else { break };
        let after = &rest[at..];
        let name = if after.starts_with("</") { "</pasted_content".len() } else { "<pasted_content".len() };
        // Only the tag itself: `<pasted_content` and then a space or `>`.
        let tag_end = match after[name..].chars().next() {
            Some(' ' | '>') => after.find('>'),
            _ => None,
        };
        match tag_end {
            Some(end) => {
                out.push_str(&rest[..at]);
                rest = &rest[at + end + 1..];
            }
            None => {
                out.push_str(&rest[..at + name]);
                rest = &rest[at + name..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// What lies between `<tag>` and `</tag>`, the first time.
fn inside<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close).map_or(text.len(), |end| start + end);
    Some(&text[start..end])
}

/// The text without every `<tag>…</tag>`.
fn strip(text: &str, tag: &str) -> String {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        out.push_str(&rest[..start]);
        match rest[start..].find(&close) {
            Some(end) => rest = &rest[start + end + close.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A command's output without the terminal's escape sequences: its colours
/// are for a terminal, not for a chat.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'[') {
            chars.next();
            // Parameters and intermediates up to the final byte.
            for c in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&c) {
                    break;
                }
            }
        }
    }
    out
}

/// The one line of a tool call worth showing. Data the agent chose, shown as
/// such: a command, a path, a pattern.
pub fn summary(tool: &str, input: &Value) -> String {
    let field = |name: &str| input.get(name).and_then(Value::as_str);
    let line = match tool {
        "Bash" => field("command"),
        "Read" | "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => field("file_path").or(field("notebook_path")),
        "Grep" | "Glob" => field("pattern"),
        "WebFetch" => field("url"),
        "WebSearch" => field("query"),
        "Agent" | "Task" => field("description"),
        _ => None,
    }
    .map(str::to_string)
    .or_else(|| input.as_object()?.values().find_map(Value::as_str).map(str::to_string))
    .unwrap_or_default();
    cut(line.lines().next().unwrap_or_default(), SUMMARY_CHARS)
}

/// What a tool call does, line by line: a diff for an edit, the command for
/// a shell, the input itself for anything else.
pub fn detail(tool: &str, input: &Value) -> Vec<ChatLine> {
    let field = |name: &str| input.get(name).and_then(Value::as_str);
    let lines = |text: &str, mark| -> Vec<ChatLine> {
        text.lines().take(DETAIL_LINES).map(|line| ChatLine { mark, text: cut(line, DETAIL_LINE_CHARS) }).collect()
    };
    let mut out = match tool {
        "Edit" => {
            let mut out = lines(field("old_string").unwrap_or_default(), LineMark::Removed);
            out.extend(lines(field("new_string").unwrap_or_default(), LineMark::Added));
            out
        }
        "MultiEdit" => input
            .get("edits")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|edit| {
                let text = |name: &str| edit.get(name).and_then(Value::as_str).unwrap_or_default();
                let mut out = lines(text("old_string"), LineMark::Removed);
                out.extend(lines(text("new_string"), LineMark::Added));
                out
            })
            .collect(),
        "Write" => lines(field("content").unwrap_or_default(), LineMark::Added),
        "Bash" => lines(field("command").unwrap_or_default(), LineMark::Context),
        "Read" | "Glob" | "Grep" | "WebFetch" | "WebSearch" => Vec::new(),
        _ => lines(&serde_json::to_string_pretty(input).unwrap_or_default(), LineMark::Context),
    };
    out.truncate(DETAIL_LINES * 2);
    out
}

/// At most `chars` characters, an ellipsis where it was cut.
pub fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests;
