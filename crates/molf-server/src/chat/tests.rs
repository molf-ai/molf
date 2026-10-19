use std::path::{Path, PathBuf};

use molf_proto::{ChatAsk, ChatItem, SessionId, Update};
use serde_json::json;

use super::*;

const S: SessionId = SessionId(7);

fn conversation(name: &str) -> Conversation {
    Conversation { id: name.into(), transcript: PathBuf::from(format!("/c/{name}.jsonl")) }
}

fn said(text: &str) -> String {
    json!({ "type": "user", "uuid": text, "message": { "role": "user", "content": text } }).to_string() + "\n"
}

/// A chat on `name`'s transcript, read from its start, with client 1
/// showing it and sent everything so far.
fn watched(name: &str) -> Chat {
    let mut chat = Chat::default();
    chat.set_conversation(Some(conversation(name)));
    chat.add_viewer(1);
    chat.take(&path(name), 0, b"");
    chat.updates(S);
    chat
}

fn path(name: &str) -> PathBuf {
    PathBuf::from(format!("/c/{name}.jsonl"))
}

fn sent(update: &Update) -> (bool, u64, Vec<String>) {
    let Update::Chat { reset, first, items, .. } = update else { panic!("{update:?}") };
    let texts = items
        .iter()
        .map(|item| match item {
            ChatItem::User { text, .. } => text.clone(),
            other => format!("{other:?}"),
        })
        .collect();
    (*reset, *first, texts)
}

fn take(chat: &mut Chat, name: &str, bytes: &str) -> bool {
    let at = chat.read_from().and_then(|from| from.offset).unwrap_or(0);
    chat.take(Path::new(&path(name)), at, bytes.as_bytes())
}

#[test]
fn a_viewer_gets_everything_once_and_then_only_what_is_new() {
    let mut chat = watched("a");
    assert!(take(&mut chat, "a", &(said("one") + &said("two"))));
    chat.add_viewer(2);
    let updates = chat.updates(S);
    assert_eq!(updates.len(), 2);
    assert_eq!(sent(&updates[0].1), (false, 0, vec!["one".into(), "two".into()]), "client 1 had the empty start");
    assert_eq!(sent(&updates[1].1), (true, 0, vec!["one".into(), "two".into()]), "client 2 starts whole");
    assert!(take(&mut chat, "a", &said("three")));
    let updates = chat.updates(S);
    assert!(updates.iter().all(|(_, update)| sent(update) == (false, 2, vec!["three".into()])));
    assert!(chat.updates(S).is_empty(), "nothing new is nothing sent");
}

#[test]
fn a_line_written_in_parts_is_read_once_whole() {
    let mut chat = watched("a");
    let line = said("whole");
    let (head, tail) = line.split_at(10);
    assert!(!take(&mut chat, "a", head), "half a line is nothing yet");
    assert!(take(&mut chat, "a", tail));
    assert_eq!(sent(&chat.updates(S)[0].1).2, vec!["whole".to_string()]);
}

#[test]
fn the_same_record_twice_is_one_item() {
    let mut chat = watched("a");
    take(&mut chat, "a", &(said("once") + &said("once")));
    assert_eq!(sent(&chat.updates(S)[0].1).2.len(), 1);
}

#[test]
fn bytes_of_another_file_or_from_another_place_are_not_taken() {
    let mut chat = watched("a");
    assert!(!chat.take(&path("b"), 0, said("elsewhere").as_bytes()));
    assert!(!chat.take(&path("a"), 999, said("ahead").as_bytes()), "read from a place nobody asked for");
    assert!(chat.updates(S).is_empty());
}

#[test]
fn a_first_read_inside_the_file_starts_at_its_next_line() {
    let mut chat = Chat::default();
    chat.set_conversation(Some(conversation("a")));
    chat.add_viewer(1);
    let bytes = format!("tail of a line before}}\n{}", said("first whole"));
    assert!(chat.take(&path("a"), 4096, bytes.as_bytes()));
    assert_eq!(sent(&chat.updates(S)[0].1), (true, 0, vec!["first whole".into()]));
}

#[test]
fn another_conversation_starts_over_for_everyone_watching() {
    let mut chat = watched("a");
    take(&mut chat, "a", &said("old"));
    chat.updates(S);
    assert!(chat.set_conversation(Some(conversation("b"))));
    assert_eq!(chat.read_from().map(|from| (from.transcript, from.offset)), Some((path("b"), None)));
    take(&mut chat, "b", &said("new"));
    assert_eq!(sent(&chat.updates(S)[0].1), (true, 0, vec!["new".into()]));
    assert!(!chat.set_conversation(Some(conversation("b"))), "the same one again is no news");
}

#[test]
fn an_ended_agent_keeps_its_chat_and_a_resumed_one_reads_on() {
    let mut chat = watched("a");
    take(&mut chat, "a", &said("before"));
    chat.updates(S);
    assert!(!chat.set_conversation(None));
    assert!(chat.read_from().is_none(), "nothing to read while no agent writes");
    assert!(!chat.set_conversation(Some(conversation("a"))), "resumed into the same file: read on");
    take(&mut chat, "a", &said("after"));
    assert_eq!(sent(&chat.updates(S)[0].1), (false, 1, vec!["after".into()]));
}

#[test]
fn a_file_written_anew_is_read_again_from_its_start() {
    let mut chat = watched("a");
    take(&mut chat, "a", &said("one"));
    chat.updates(S);
    chat.restart();
    assert_eq!(chat.read_from().and_then(|from| from.offset), Some(0));
    chat.take(&path("a"), 0, said("one again").as_bytes());
    assert_eq!(sent(&chat.updates(S)[0].1), (true, 0, vec!["one again".into()]));
}

#[test]
fn a_long_conversation_sheds_its_oldest_rows_and_a_viewer_behind_them_starts_over() {
    let mut chat = watched("a");
    let many: String = (0..KEPT + 1).map(|i| said(&format!("m{i}"))).collect();
    take(&mut chat, "a", &many);
    assert_eq!(chat.first, SHED as u64);
    let (reset, first, items) = sent(&chat.updates(S)[0].1);
    assert_eq!((reset, first, items.len()), (true, SHED as u64, KEPT + 1 - SHED));
}

#[test]
fn nobody_watching_is_nothing_to_read() {
    let mut chat = watched("a");
    assert!(chat.read_from().is_some());
    chat.remove_viewer(1);
    assert!(chat.read_from().is_none());
}

#[test]
fn a_question_goes_out_and_ends() {
    let mut chat = watched("a");
    let ask = ChatAsk {
        id: "ask-1".into(),
        tool: "Bash".into(),
        summary: "rm -rf target".into(),
        detail: Vec::new(),
        answerable: true,
    };
    assert!(chat.set_ask(Some(ask.clone())));
    assert!(!chat.set_ask(Some(ask.clone())), "the same question again");
    let Update::Chat { live, items, reset, .. } = &chat.updates(S)[0].1 else { panic!() };
    assert_eq!((live.ask.as_ref(), items.len(), *reset), (Some(&ask), 0, false));
    assert!(chat.set_ask(None));
    let Update::Chat { live, .. } = &chat.updates(S)[0].1 else { panic!() };
    assert_eq!(live.ask, None);
}

#[test]
fn the_model_and_the_mode_ride_in_the_live_part() {
    let mut chat = watched("a");
    let answer = json!({
        "type": "assistant", "uuid": "a1",
        "message": { "model": "claude-opus-5-5", "content": [{ "type": "text", "text": "Done." }] }
    })
    .to_string()
        + "\n"
        + &json!({ "type": "permission-mode", "permissionMode": "plan" }).to_string()
        + "\n";
    take(&mut chat, "a", &answer);
    let Update::Chat { live, .. } = &chat.updates(S)[0].1 else { panic!() };
    assert_eq!((live.model.as_deref(), live.mode.as_deref()), (Some("claude-opus-5-5"), Some("plan")));
    assert_eq!(chat.conversation().map(|c| c.id.as_str()), Some("a"));
    assert_eq!(live.transcript, Some(WirePath::from("/c/a.jsonl")), "where it is read from, to copy");
}

/// D362: the product name comes with the model the CLI says the
/// conversation runs on, and goes when an answer names another model.
#[test]
fn the_models_product_name_holds_for_that_model_only() {
    let mut chat = watched("a");
    let model = |uuid: &str, id: &str, name: &str| {
        json!({ "type": "attachment", "uuid": uuid,
                "attachment": { "type": "model", "identity": { "modelId": id, "marketingName": name } } })
        .to_string()
            + "\n"
    };
    let answer = |uuid: &str, id: &str| {
        json!({ "type": "assistant", "uuid": uuid,
                "message": { "model": id, "content": [{ "type": "text", "text": "ok" }] } })
        .to_string()
            + "\n"
    };
    take(&mut chat, "a", &(model("m1", "claude-opus-5-5", "Opus 5.5") + &answer("a1", "claude-opus-5-5")));
    let Update::Chat { live, .. } = &chat.updates(S)[0].1 else { panic!() };
    assert_eq!((live.model.as_deref(), live.model_name.as_deref()), (Some("claude-opus-5-5"), Some("Opus 5.5")));
    take(&mut chat, "a", &answer("a2", "claude-sonnet-5-5"));
    let Update::Chat { live, .. } = &chat.updates(S)[0].1 else { panic!() };
    assert_eq!((live.model.as_deref(), live.model_name.as_deref()), (Some("claude-sonnet-5-5"), None));
}

/// D362: the effort is the run's: a hook's word goes out in the live part,
/// survives `/clear` and the run's end, and nothing said changes nothing.
#[test]
fn the_effort_rides_in_the_live_part_and_outlives_the_conversation() {
    let mut chat = watched("a");
    assert!(chat.set_effort(Some("high".into())));
    assert!(!chat.set_effort(Some("high".into())), "the same again is no news");
    let Update::Chat { live, .. } = &chat.updates(S)[0].1 else { panic!() };
    assert_eq!(live.effort.as_deref(), Some("high"));
    assert!(!chat.set_effort(None), "the run ended: the last word stays");
    chat.set_conversation(Some(conversation("b")));
    let Update::Chat { live, reset, .. } = &chat.updates(S)[0].1 else { panic!() };
    assert!(*reset);
    assert_eq!(live.effort.as_deref(), Some("high"), "a new conversation of the same run");
}
