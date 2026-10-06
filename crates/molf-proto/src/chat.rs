//! A Claude Code session as a chat (D200): what the daemon keeps of the
//! conversation, as molf's plugin inside the CLI reported it, and what the
//! window sends back into it.
//!
//! The terminal stays the agent's: the plugin only reports and relays, so
//! the conversation here is a second view of the same run, never a second
//! run. Items are append-only and numbered from the start of the run, which
//! is what lets a window take only what it has not seen.

use serde::{Deserialize, Serialize};

fn is_false(value: &bool) -> bool {
    !*value
}

/// One row of the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatItem {
    /// What the person sent, typed in the terminal or the chat alike.
    User { text: String },
    /// A text block of the agent's answer.
    Assistant { text: String },
    /// A tool the agent called. `summary` is the one line worth showing —
    /// the command, the file, the pattern — and is data, not a label.
    Tool { id: String, name: String, summary: String },
    /// What the tool of `id` gave back, cut to what a chat can show.
    Result {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "is_false")]
        error: bool,
    },
}

/// A permission the agent waits for, as the chat shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAsk {
    /// The tool call's id: what an answer names.
    pub id: String,
    pub tool: String,
    pub summary: String,
    /// What the call would do, line by line: a diff for an edit, the
    /// command for a shell.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail: Vec<ChatLine>,
}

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

/// What changes as the agent works, sent whole with every change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatLive {
    /// The answer as it is being written, until its block is complete and
    /// arrives as an item.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub streaming: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<ChatAsk>,
    /// The model, as Claude Code names it (`claude-opus-5-5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The permission mode, as Claude Code names it (`default`, `plan`).
    /// Shown, never set from here: there is no way to set it but the
    /// terminal's own (D200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

/// Something the window asks the agent to do besides reading a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCommandInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum ChatCommand {
    /// `/model <name>`.
    Model { name: String },
    /// `/effort <level>`.
    Effort { level: String },
    /// Ends the running turn, as Esc would.
    Interrupt,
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
    }

    #[test]
    fn a_quiet_live_part_is_empty_on_the_wire() {
        assert_eq!(serde_json::to_string(&ChatLive::default()).unwrap(), "{}");
    }
}
