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
    ChatItem::User { text: text.into(), images: 0 }
}

fn note(note: NoteKind, text: &str) -> ChatItem {
    ChatItem::Note { note, text: text.into(), detail: String::new() }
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
            ChatItem::User { text, .. } | ChatItem::Assistant { text } | ChatItem::Thinking { text } => {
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
    // A command is the person's, but not a message (D360): a note.
    assert_eq!(rest[0], &note(NoteKind::Command, "/model sonnet"), "a slash command as the person typed it");
    assert_eq!(rest[1], &note(NoteKind::Output, "Set model to sonnet"), "its output without the terminal's colours");
    assert_eq!(rest[2], &user("also update the changelog"), "a message queued while the agent worked");
    assert_eq!(rest[3], &note(NoteKind::Interrupted, ""));
    assert_eq!(rest[4], &note(NoteKind::Command, "!git status"));
    assert_eq!(rest[5], &note(NoteKind::Output, "On branch main\nnothing to commit"));
    assert_eq!(
        rest[6],
        &ChatItem::User { text: "What is wrong in this screenshot?".into(), images: 1 },
        "the text beside an image, and the image counted"
    );
    assert!(
        matches!(rest[7], ChatItem::Note { note: NoteKind::Error, text, .. } if text.starts_with("API Error: 529"))
    );
    assert_eq!(rest[8], &note(NoteKind::Compacted, ""));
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

// ── Claude Code 2.1.302: lines the CLI writes in the person's name (D360) ──

/// The same conversation's shapes in 2.1.302, with every kind of line the
/// CLI writes as the user's that the 2026-10-19 survey found. Made up.
const FIXTURE_302: &str = include_str!("../../../tests/fixtures/claude-transcript-2.1.302.jsonl");

/// What line `n` (from 0) of the 2.1.302 fixture reads as.
fn line_302(n: usize) -> Line {
    read(FIXTURE_302.lines().nth(n).expect("a line of the fixture"))
}

fn items_302(n: usize) -> Vec<ChatItem> {
    line_302(n).items
}

fn task(note: NoteKind, text: &str, detail: &str) -> ChatItem {
    ChatItem::Note { note, text: text.into(), detail: detail.into() }
}

#[test]
fn a_task_that_came_back_is_a_notice_with_its_result_not_a_message() {
    assert_eq!(
        items_302(5),
        [task(
            NoteKind::TaskDone,
            "Background command \"Run the test suite\" completed (exit code 0)",
            "42 passed, 0 failed"
        )]
    );
}

#[test]
fn a_task_that_failed_says_so_with_its_result_and_note() {
    assert_eq!(
        items_302(6),
        [task(
            NoteKind::TaskFailed,
            "Background command \"Build the docs\" failed with exit code 2",
            "error: missing file docs/index.md\n\nRead the output file for the whole log."
        )]
    );
}

#[test]
fn a_task_killed_or_stopped_is_stopped() {
    assert_eq!(
        items_302(7),
        [task(
            NoteKind::TaskStopped,
            "Background command \"pnpm dev\" was stopped",
            "The task was killed when the session ended."
        )]
    );
    assert_eq!(items_302(8), [task(NoteKind::TaskStopped, "Agent \"Explore the router\" was stopped", "")]);
}

#[test]
fn a_task_line_without_origin_is_known_by_its_tag() {
    assert_eq!(items_302(9), [task(NoteKind::Task, "Background command \"lint\" finished", "")], "no status: no claim");
    assert_eq!(items_302(10), [task(NoteKind::TaskDone, "Background command \"format\" completed (exit code 0)", "")]);
}

#[test]
fn a_reminder_alone_is_nothing_and_inside_a_message_is_cut_out() {
    assert!(items_302(11).is_empty());
    assert_eq!(items_302(12), [user("Now fix the router")]);
}

#[test]
fn a_slash_command_is_a_command_and_its_output_a_note() {
    assert_eq!(items_302(13), [note(NoteKind::Command, "/effort high")]);
    assert!(items_302(14).is_empty(), "the CLI's own command text (isMeta)");
    assert_eq!(items_302(15), [note(NoteKind::Output, "Set effort level to high: deeper reasoning for hard problems")]);
    assert_eq!(items_302(16), [note(NoteKind::Output, "Unknown effort level: turbo")]);
    assert!(items_302(17).is_empty(), "the caveat");
}

#[test]
fn both_interruptions_are_one_note() {
    assert_eq!(items_302(18), [note(NoteKind::Interrupted, "")]);
    assert_eq!(items_302(19), [note(NoteKind::Interrupted, "")]);
}

#[test]
fn a_shell_command_is_a_command_and_its_output_a_note() {
    assert_eq!(items_302(20), [note(NoteKind::Command, "!ls src")]);
    assert_eq!(items_302(21), [note(NoteKind::Output, "main.ts\nrouter.ts")]);
}

#[test]
fn pasted_text_is_unwrapped_and_a_hooks_addition_cut_out() {
    assert_eq!(items_302(22), [user("Look at this log: GET /api 500\nGET /api 500 and tell me why")]);
    assert_eq!(items_302(23), [user("Run the linter")]);
}

#[test]
fn a_message_with_pictures_counts_them_and_their_bookkeeping_is_left_out() {
    assert_eq!(items_302(24), [ChatItem::User { text: "[Image #1] [Image #2] what is wrong".into(), images: 2 }]);
    assert!(items_302(25).is_empty(), "where the picture came from (isMeta)");
    assert!(items_302(26).is_empty(), "its size (isMeta)");
}

#[test]
fn a_task_handed_in_as_queued_is_not_a_message() {
    assert!(items_302(27).is_empty());
}

#[test]
fn the_clis_notices_are_notices_and_its_retries_and_recaps_bookkeeping() {
    assert_eq!(
        items_302(28),
        [task(
            NoteKind::Notice,
            "Opus is overloaded right now: this turn used Sonnet.",
            "It goes back to Opus by itself."
        )]
    );
    assert!(items_302(29).is_empty(), "a retry");
    assert_eq!(items_302(30), [note(NoteKind::Notice, "This request was answered by Sonnet 5.5 instead.")]);
    assert!(items_302(31).is_empty(), "the recap after a pause");
}

#[test]
fn another_origin_is_never_the_persons_message() {
    assert!(items_302(32).is_empty(), "a peer, isMeta");
    assert!(items_302(33).is_empty(), "a peer");
    assert!(items_302(34).is_empty(), "an origin not seen before");
}

#[test]
fn the_persons_text_that_starts_like_a_tag_is_theirs() {
    assert_eq!(items_302(35), [user("<div> is not centred on the page")]);
    assert_eq!(items_302(36), [user("<task-notification> is what the log line starts with, why?")]);
}

#[test]
fn the_model_comes_with_its_product_name_when_the_cli_says_it() {
    let first = line_302(1);
    assert_eq!((first.model.as_deref(), first.model_name.as_deref()), (Some("claude-opus-5-5"), Some("Opus 5.5")));
    assert!(first.items.is_empty());
    let switched = line_302(37);
    assert_eq!(switched.model_name.as_deref(), Some("Sonnet 5.5"));
    let answer = line_302(38);
    assert_eq!((answer.model.as_deref(), answer.model_name), (Some("claude-sonnet-5-5"), None));
}

#[test]
fn the_whole_302_conversation_has_no_bubble_the_person_did_not_write() {
    let said: Vec<String> = FIXTURE_302
        .lines()
        .flat_map(|line| read(line).items)
        .filter_map(|item| match item {
            ChatItem::User { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        said,
        [
            "Start the dev server and watch the tests",
            "Now fix the router",
            "Look at this log: GET /api 500\nGET /api 500 and tell me why",
            "Run the linter",
            "[Image #1] [Image #2] what is wrong",
            "<div> is not centred on the page",
            "<task-notification> is what the log line starts with, why?",
        ]
    );
}

#[test]
fn a_wrapper_that_only_looks_like_pasted_content_is_left() {
    assert_eq!(unwrap_pasted("<pasted_contentious> stays"), "<pasted_contentious> stays");
    assert_eq!(unwrap_pasted("a <pasted_content id=\"2\">b</pasted_content id=\"2\"> c"), "a b c");
    assert_eq!(unwrap_pasted("open <pasted_content id=\"3\">never closed"), "open never closed");
}

#[test]
fn a_task_notification_with_nothing_readable_is_still_a_notice() {
    let line = json!({
        "type": "user",
        "origin": { "kind": "task-notification" },
        "message": { "role": "user", "content": "<task-notification><status>exploded</status></task-notification>" }
    })
    .to_string();
    assert_eq!(read(&line).items, [task(NoteKind::Task, "", "")]);
}
