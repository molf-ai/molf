use molf_proto::{ChatItem, ChatLine, LineMark, NoteKind};
use serde_json::json;

use super::*;

/// A conversation in Claude Code's own shapes (2.1.295), with every kind
/// of line the reader knows and some it ignores. The contents are made up.
const FIXTURE: &str = include_str!("../../../tests/fixtures/claude-transcript-2.1.295.jsonl");

fn all() -> Vec<ChatItem> {
    FIXTURE.lines().flat_map(|line| read(line).items).collect()
}

fn user(text: &str) -> ChatItem {
    ChatItem::User { text: text.into() }
}

#[test]
fn a_conversation_reads_as_what_was_said_and_done() {
    let items = all();
    assert_eq!(items[0], user("Fix the failing test in parser.rs"));
    assert!(matches!(&items[1], ChatItem::Thinking { text } if text.starts_with("The parser returns None")));
    assert_eq!(items[2], ChatItem::Assistant { text: "I'll run the parser tests first.".into() });
    let ChatItem::Tool { id, name, summary, detail } = &items[3] else { panic!("{:?}", items[3]) };
    assert_eq!((id.as_str(), name.as_str()), ("toolu_01", "Bash"));
    assert_eq!(summary, "cargo test -p parser", "the first line of the command");
    assert_eq!(detail.len(), 2, "the whole command in the detail");
    let ChatItem::Result { id, text, error } = &items[4] else { panic!("{:?}", items[4]) };
    assert_eq!(id, "toolu_01");
    assert!(text.starts_with("test parse_empty ... FAILED") && *error);
    let ChatItem::Tool { name, summary, detail, .. } = &items[5] else { panic!("{:?}", items[5]) };
    assert_eq!((name.as_str(), summary.as_str()), ("Edit", "/srv/app/src/parser.rs"));
    let marks: Vec<LineMark> = detail.iter().map(|line| line.mark).collect();
    assert_eq!(marks, [LineMark::Removed, LineMark::Removed, LineMark::Added, LineMark::Added]);
    assert_eq!(
        items[6],
        ChatItem::Result {
            id: "toolu_02".into(),
            text: "The file /srv/app/src/parser.rs has been updated.".into(),
            error: false
        },
        "a result in blocks reads as its text"
    );
    assert!(matches!(&items[7], ChatItem::Assistant { text } if text.contains("```rust")), "Markdown kept as it is");
}

#[test]
fn what_is_not_the_conversation_is_left_out() {
    let items = all();
    let said = |needle: &str| {
        items.iter().any(|item| match item {
            ChatItem::User { text } | ChatItem::Assistant { text } | ChatItem::Thinking { text } => {
                text.contains(needle)
            }
            ChatItem::Note { text, .. } => text.contains(needle),
            _ => false,
        })
    };
    assert!(!said("subagent"), "a subagent's lines are its own conversation");
    assert!(!said("Caveat"), "the CLI's own text sent as the user's");
    assert!(!said("continued from a previous conversation"), "a compaction's summary");
    assert!(!said("system-reminder") && !said("opened the file"), "reminders inside a message");
    assert!(!said("half a line"), "a line that is not JSON");
}

#[test]
fn commands_interruptions_and_the_clis_own_news_are_notes() {
    let items = all();
    let rest: Vec<&ChatItem> = items.iter().skip(8).collect();
    assert_eq!(rest[0], &user("/model sonnet"), "a slash command as the person typed it");
    assert_eq!(
        rest[1],
        &ChatItem::Note { note: NoteKind::Output, text: "Set model to sonnet".into() },
        "its output without the terminal's colours"
    );
    assert_eq!(rest[2], &user("also update the changelog"), "a message queued while the agent worked");
    assert_eq!(rest[3], &ChatItem::Note { note: NoteKind::Interrupted, text: String::new() });
    assert_eq!(rest[4], &user("!git status"));
    assert_eq!(rest[5], &ChatItem::Note { note: NoteKind::Output, text: "On branch main\nnothing to commit".into() });
    assert_eq!(rest[6], &user("What is wrong in this screenshot?"), "the text beside an image");
    assert!(matches!(rest[7], ChatItem::Note { note: NoteKind::Error, text } if text.starts_with("API Error: 529")));
    assert_eq!(rest[8], &ChatItem::Note { note: NoteKind::Compacted, text: String::new() });
    assert_eq!(rest.len(), 9);
}

#[test]
fn the_model_and_the_mode_are_read_along() {
    let lines: Vec<Line> = FIXTURE.lines().map(read).collect();
    assert_eq!(lines[0].mode.as_deref(), Some("default"));
    assert!(lines.iter().filter_map(|line| line.model.as_deref()).all(|model| model == "claude-opus-5-5"));
    assert!(lines.iter().any(|line| line.model.is_some()));
    assert_eq!(lines.iter().filter_map(|line| line.mode.as_deref()).next_back(), Some("acceptEdits"));
    assert_eq!(lines[2].uuid.as_deref(), Some("u-0001"));
}

#[test]
fn anything_unknown_is_nothing() {
    for line in [
        "",
        "{",
        "[1,2]",
        "null",
        r#"{"type":"teleport"}"#,
        r#"{"type":"user"}"#,
        r#"{"type":"assistant","message":{"content":42}}"#,
    ] {
        assert!(read(line).items.is_empty(), "{line}");
    }
}

#[test]
fn a_long_output_is_cut_and_says_so() {
    let line = json!({
        "type": "user",
        "message": { "role": "user", "content": [
            { "type": "tool_result", "tool_use_id": "t", "content": "x".repeat(RESULT_CHARS + 50) }
        ]}
    })
    .to_string();
    let [ChatItem::Result { text, .. }] = &read(&line).items[..] else { panic!() };
    assert_eq!(text.chars().count(), RESULT_CHARS + 1);
    assert!(text.ends_with('…'));
}

#[test]
fn a_tool_without_a_known_field_shows_its_first_text() {
    let input = json!({ "n": 1, "query": "first" });
    assert_eq!(summary("mcp__x__search", &input), "first");
    let detail = detail("mcp__x__search", &input);
    assert!(detail.iter().all(|line| line.mark == LineMark::Context));
    assert!(detail.contains(&ChatLine { mark: LineMark::Context, text: "  \"query\": \"first\"".into() }));
}
