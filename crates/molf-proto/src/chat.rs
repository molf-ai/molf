//! An agent's conversation as a chat (D292): what the daemon reads of it
//! from the agent's own transcript, and what a client sends back.
//!
//! The terminal stays the agent's: the chat is a second view of the same
//! run, never a second run, and what is sent from it reaches the agent as
//! typing would (`Call::Submit`). Items are append-only and numbered from
//! the start of the conversation, which is what lets a client take only
//! what it has not seen.

use serde::{Deserialize, Serialize};

use crate::WirePath;

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// One row of the conversation. Every text in it is data — the person's
/// words, the agent's, a tool's — shown as it is, never a label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatItem {
    /// What the person sent, typed in the terminal or the chat alike.
    /// `images`: how many pictures came with it — the text names them
    /// `[Image #N]`, as the agent's own input box does.
    User {
        text: String,
        #[serde(default, skip_serializing_if = "is_zero")]
        images: u32,
    },
    /// A text block of the agent's answer, in Markdown.
    Assistant { text: String },
    /// The agent's reasoning before an answer: shown folded.
    Thinking { text: String },
    /// A tool the agent called. `summary` is the one line worth showing —
    /// the command, the file, the pattern; `detail` is its input, line by
    /// line, cut to what a chat shows.
    Tool {
        id: String,
        name: String,
        summary: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        detail: Vec<ChatLine>,
    },
    /// What the tool of `id` gave back, cut to what a chat can show.
    Result {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "is_false")]
        error: bool,
    },
    /// Something the agent's program said about the conversation rather
    /// than in it; `text` is its own words, where it has any, and `detail`
    /// what opens under it — a background task's result (D360).
    Note {
        note: NoteKind,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    /// The output of a command the person ran in the agent (`/cost`, `!ls`).
    Output,
    /// The agent's request failed: the service's own message.
    Error,
    /// The person stopped the turn.
    Interrupted,
    /// The conversation was compacted: what came before is a summary now.
    Compacted,
    /// A command the person ran in the agent: `text` is it as typed —
    /// `/model sonnet`, `!git status` (D360). Not a message: the agent's
    /// program answers it, the model never sees it.
    Command,
    /// A background task — a shell or a subagent the agent left running —
    /// came back: `text` is its summary, `detail` its result or note.
    /// `Task` is one whose status this reader does not know.
    TaskDone,
    TaskFailed,
    TaskStopped,
    Task,
    /// The agent's program told the person something in its own words: a
    /// notice, a warning, a fallback to another model.
    Notice,
}

/// A line of a tool's input or of a permission's detail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatLine {
    pub mark: LineMark,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineMark {
    Context,
    Added,
    Removed,
}

/// A question the agent waits on the person for (D293): a permission for a
/// tool, as its hook described it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAsk {
    /// Names this question: what an answer names, so that an answer to a
    /// question already gone is no answer to the next one.
    pub id: String,
    pub tool: String,
    pub summary: String,
    /// What the call would do, line by line: a diff for an edit, the
    /// command for a shell.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail: Vec<ChatLine>,
    /// Allow and Deny can answer it from the chat; otherwise — a question
    /// with choices of its own, a plan to approve — it is answered in the
    /// terminal.
    #[serde(default, skip_serializing_if = "is_false")]
    pub answerable: bool,
}

/// What changes as the agent works, sent whole with every change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatLive {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<ChatAsk>,
    /// The model of the last answer, as the agent names it
    /// (`claude-opus-5-5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The permission mode, as Claude Code names it (`default`, `plan`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The model's own product name, as the agent's program wrote it down
    /// beside `model` (`Opus 5.5`): data, never a label (D362).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    /// The reasoning effort the agent's turns run at, as its hooks said it
    /// last (`high`, `xhigh`); none until one has (D362).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The conversation's file on the agent's host, for a person who wants
    /// to open it themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<WirePath>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_say_what_they_are() {
        let item = ChatItem::Result { id: "t1".into(), text: "ok".into(), error: false };
        assert_eq!(serde_json::to_string(&item).unwrap(), r#"{"kind":"result","id":"t1","text":"ok"}"#);
        let back: ChatItem = serde_json::from_str(r#"{"kind":"result","id":"t1","text":"no","error":true}"#).unwrap();
        assert_eq!(back, ChatItem::Result { id: "t1".into(), text: "no".into(), error: true });
        let note = ChatItem::Note { note: NoteKind::Interrupted, text: String::new(), detail: String::new() };
        assert_eq!(serde_json::to_string(&note).unwrap(), r#"{"kind":"note","note":"interrupted"}"#);
        let user = ChatItem::User { text: "hi".into(), images: 0 };
        assert_eq!(serde_json::to_string(&user).unwrap(), r#"{"kind":"user","text":"hi"}"#);
        let back: ChatItem = serde_json::from_str(r#"{"kind":"user","text":"[Image #1] see","images":1}"#).unwrap();
        assert_eq!(back, ChatItem::User { text: "[Image #1] see".into(), images: 1 });
        let task: ChatItem =
            serde_json::from_str(r#"{"kind":"note","note":"task_failed","text":"build","detail":"exit 1"}"#).unwrap();
        assert_eq!(task, ChatItem::Note { note: NoteKind::TaskFailed, text: "build".into(), detail: "exit 1".into() });
    }

    #[test]
    fn a_quiet_live_part_is_empty_on_the_wire() {
        assert_eq!(serde_json::to_string(&ChatLive::default()).unwrap(), "{}");
        let live = ChatLive {
            model: Some("claude-opus-5-5".into()),
            model_name: Some("Opus 5.5".into()),
            effort: Some("xhigh".into()),
            transcript: Some(WirePath::from("/home/a/.claude/projects/x/1.jsonl")),
            ..ChatLive::default()
        };
        for encoding in [crate::Encoding::Json, crate::Encoding::MessagePack] {
            let back: ChatLive = encoding.decode(&encoding.encode(&live).unwrap()).unwrap();
            assert_eq!(back, live);
        }
    }

    #[test]
    fn items_survive_message_pack() {
        let items = vec![
            ChatItem::User { text: "fix it".into(), images: 2 },
            ChatItem::Note { note: NoteKind::Command, text: "/model sonnet".into(), detail: String::new() },
            ChatItem::Note { note: NoteKind::TaskStopped, text: "watch".into(), detail: "stopped by hand".into() },
            ChatItem::Tool {
                id: "toolu_1".into(),
                name: "Edit".into(),
                summary: "/a.rs".into(),
                detail: vec![ChatLine { mark: LineMark::Removed, text: "x".into() }],
            },
            ChatItem::Thinking { text: "hm".into() },
        ];
        for encoding in [crate::Encoding::Json, crate::Encoding::MessagePack] {
            let back: Vec<ChatItem> = encoding.decode(&encoding.encode(&items).unwrap()).unwrap();
            assert_eq!(back, items);
        }
    }
}
