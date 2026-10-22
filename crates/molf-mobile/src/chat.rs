//! A session's agent as a chat, as Kotlin and Swift see it (D292): attach
//! and let go, the conversation as rows, a message sent whole (D291) and
//! shown at once, the agent stopped, a permission answered (D293). The rows
//! are made here, not in the interface: a tool's result drawn on its own
//! tool's row, the messages still on their way after the conversation — the
//! rules of the copy are `molf_core::chat`'s, the same as the window's.

use molf_core::chat::{
    ChatStore, Sending,
    activity::{ActivityGroup, Entry, ToolKind},
};
use molf_proto::{
    Attachment, Call, CallResult, ChatItem, ChatLine, ErrorCode, InputEvent, KeyAction, KeyInput, LineMark, NoteKind,
    SessionId, UPLOAD_MAX, UPLOAD_PIECE, Upload, WirePath,
};

use crate::api::Core;

/// How long one piece of a picture may take to be answered: a phone on a
/// slow network sends a quarter of a megabyte.
const PIECE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// A picture in a message (D365): where the daemon put it
/// (`chat_upload`), pasted before the byte `at` of the message's text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatPicture {
    pub at: u32,
    pub path: String,
}

/// What became of `chat_upload`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ChatUpload {
    /// On the session's host at `path`: what `ChatPicture` names.
    Uploaded { path: String },
    /// More than the daemon takes (20 MB).
    TooLarge,
    /// Not there: no connection, the session gone, the host's disk.
    Failed,
}

/// The chat as held now.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChatSnapshot {
    /// The daemon has answered since the chat was attached: before, an
    /// empty chat is loading, not empty.
    pub loaded: bool,
    pub rows: Vec<ChatRow>,
    /// This phone's messages the conversation does not show yet, oldest
    /// first: drawn after the rows.
    pub pending: Vec<ChatPending>,
    /// The question the agent waits on, if the chat can show one.
    pub question: Option<ChatQuestion>,
    /// The model of the last answer, as the agent names it.
    pub model: Option<String>,
    /// What to call that model: its product name as the agent wrote it
    /// down, else read from its id (`Opus 5.5`, D362).
    pub model_label: Option<String>,
    /// The effort the agent's turns run at (`high`), once a turn said it.
    pub effort: Option<String>,
    /// The permission mode, as Claude Code names it.
    pub mode: Option<String>,
}

/// One row. Every text is data — the person's words, the agent's, a
/// tool's — shown as it is. `number` is the item's place in the
/// conversation: a stable key for a list.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ChatRow {
    /// `images`: pictures sent with it, which the text names `[Image #N]`.
    User { number: u64, text: String, images: u32 },
    /// Markdown.
    Assistant { number: u64, text: String },
    /// A quiet line, collapsed by default; thoughts do not contribute to counts.
    Activity { group: ChatActivity },
    /// `detail`: what opens under it — a background task's result.
    Note { number: u64, kind: ChatNote, text: String, detail: String },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChatActivity {
    pub number: u64,
    pub counts: Vec<ChatActivityCount>,
    pub failed: u32,
    pub current: Option<u64>,
    pub items: Vec<ChatActivityItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatActivityCount {
    pub kind: ChatToolKind,
    pub count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChatToolKind {
    Commands,
    Reads,
    Edits,
    Searches,
    Agents,
    Web,
    Other,
}

impl From<ToolKind> for ChatToolKind {
    fn from(kind: ToolKind) -> Self {
        match kind {
            ToolKind::Commands => Self::Commands,
            ToolKind::Reads => Self::Reads,
            ToolKind::Edits => Self::Edits,
            ToolKind::Searches => Self::Searches,
            ToolKind::Agents => Self::Agents,
            ToolKind::Web => Self::Web,
            ToolKind::Other => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ChatActivityItem {
    /// Shown folded.
    Thinking { number: u64, text: String },
    /// `output` once the tool answered; `failed` when it answered with an
    /// error.
    Tool {
        number: u64,
        id: String,
        name: String,
        kind: ChatToolKind,
        summary: String,
        detail: Vec<ChatDetailLine>,
        output: Option<String>,
        failed: bool,
    },
}

impl ChatActivity {
    fn of(group: &ActivityGroup, store: &ChatStore) -> Self {
        let items = store.items();
        Self {
            number: group.number,
            counts: ToolKind::ALL
                .into_iter()
                .filter_map(|kind| {
                    let count = group.count(kind);
                    (count > 0).then_some(ChatActivityCount { kind: kind.into(), count })
                })
                .collect(),
            failed: group.failed,
            current: group.current.map(|i| store.first() + i as u64),
            items: group
                .items
                .clone()
                .filter_map(|i| {
                    let number = store.first() + i as u64;
                    match &items[i] {
                        ChatItem::Thinking { text } => Some(ChatActivityItem::Thinking { number, text: text.clone() }),
                        ChatItem::Tool { id, name, summary, detail } => {
                            let result = store.activity().result(items, id);
                            Some(ChatActivityItem::Tool {
                                number,
                                id: id.clone(),
                                name: name.clone(),
                                kind: ToolKind::of(name).into(),
                                summary: summary.split_whitespace().collect::<Vec<_>>().join(" "),
                                detail: lines(detail),
                                output: result.map(|(text, _)| text.to_string()),
                                failed: result.is_some_and(|(_, error)| error),
                            })
                        }
                        _ => None,
                    }
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChatNote {
    /// A command's output (`/cost`, `!ls`): `text` is it.
    Output,
    /// The agent's request failed: `text` is the service's message.
    Error,
    /// The person stopped the turn; the interface finds the words.
    Interrupted,
    /// The conversation was compacted; the interface finds the words.
    Compacted,
    /// A command the person ran (`/model sonnet`, `!ls`): `text` is it, as
    /// typed. Not a message (D360).
    Command,
    /// A background task came back: `text` is its summary, `detail` its
    /// result. `Task` is one whose ending was not said.
    TaskDone,
    TaskFailed,
    TaskStopped,
    Task,
    /// The agent's program told the person something: `text` is it.
    Notice,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatDetailLine {
    pub mark: ChatMark,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChatMark {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatPending {
    pub id: u64,
    pub text: String,
    pub state: ChatSendState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChatSendState {
    /// On its way to the daemon.
    Sending,
    /// In the agent's input, not yet in its conversation.
    Delivered,
    /// Delivered, but the agent sat at its prompt and never took it in
    /// (D448); `chat_retry` it or `chat_forget` it. Taken in late, it
    /// leaves as a delivered one does.
    NotTaken,
    /// Refused; `chat_retry` it or `chat_forget` it.
    Refused,
}

/// A permission question (D293). `answerable`: Allow and Deny answer it
/// with `chat_answer`; otherwise it is answered in the terminal.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatQuestion {
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub detail: Vec<ChatDetailLine>,
    pub answerable: bool,
}

fn lines(lines: &[ChatLine]) -> Vec<ChatDetailLine> {
    lines
        .iter()
        .map(|line| ChatDetailLine {
            mark: match line.mark {
                LineMark::Context => ChatMark::Context,
                LineMark::Added => ChatMark::Added,
                LineMark::Removed => ChatMark::Removed,
            },
            text: line.text.clone(),
        })
        .collect()
}

impl ChatSnapshot {
    pub(crate) fn of(store: &ChatStore) -> Self {
        let items = store.items();
        let rows = store
            .activity()
            .entries
            .iter()
            .filter_map(|entry| {
                let i = match entry {
                    Entry::Group(group) => return Some(ChatRow::Activity { group: ChatActivity::of(group, store) }),
                    Entry::Item(i) => *i,
                };
                let item = &items[i];
                let number = store.first() + i as u64;
                Some(match item {
                    ChatItem::User { text, images } => ChatRow::User { number, text: text.clone(), images: *images },
                    ChatItem::Assistant { text } => ChatRow::Assistant { number, text: text.clone() },
                    // Activity and results are represented by the shared groups.
                    ChatItem::Thinking { .. } | ChatItem::Tool { .. } | ChatItem::Result { .. } => return None,
                    ChatItem::Note { note, text, detail } => ChatRow::Note {
                        number,
                        kind: match note {
                            NoteKind::Output => ChatNote::Output,
                            NoteKind::Error => ChatNote::Error,
                            NoteKind::Interrupted => ChatNote::Interrupted,
                            NoteKind::Compacted => ChatNote::Compacted,
                            NoteKind::Command => ChatNote::Command,
                            NoteKind::TaskDone => ChatNote::TaskDone,
                            NoteKind::TaskFailed => ChatNote::TaskFailed,
                            NoteKind::TaskStopped => ChatNote::TaskStopped,
                            NoteKind::Task => ChatNote::Task,
                            NoteKind::Notice => ChatNote::Notice,
                        },
                        text: text.clone(),
                        detail: detail.clone(),
                    },
                })
            })
            .collect();
        let live = store.live();
        Self {
            loaded: store.received(),
            rows,
            pending: store
                .pending()
                .iter()
                .map(|pending| ChatPending {
                    id: pending.id,
                    text: pending.text.clone(),
                    state: match pending.state {
                        Sending::Out => ChatSendState::Sending,
                        Sending::Delivered => ChatSendState::Delivered,
                        Sending::NotTaken => ChatSendState::NotTaken,
                        Sending::Refused => ChatSendState::Refused,
                    },
                })
                .collect(),
            question: live.ask.as_ref().map(|ask| ChatQuestion {
                id: ask.id.clone(),
                tool: ask.tool.clone(),
                summary: ask.summary.clone(),
                detail: lines(&ask.detail),
                answerable: ask.answerable,
            }),
            model: live.model.clone(),
            model_label: molf_core::chat::models::current_label(live.model.as_deref(), live.model_name.as_deref()),
            effort: live.effort.clone(),
            mode: live.mode.clone(),
        }
    }
}

#[uniffi::export]
impl Core {
    /// Starts showing a session's agent as a chat: the conversation and
    /// every change after it come as `chat_changed`. Attached again by
    /// itself after a new connection and a return from the background.
    pub fn chat_attach(&self, host: String, session: u64) {
        self.with_link(&host, |link| link.chat_attach(SessionId(session)));
    }

    pub fn chat_detach(&self, host: String, session: u64) {
        self.with_link(&host, |link| link.chat_detach(SessionId(session)));
    }

    /// The chat as held now; `None` while it is not attached.
    pub fn chat(&self, host: String, session: u64) -> Option<ChatSnapshot> {
        self.with_link_value(&host, |link| link.chat(SessionId(session), ChatSnapshot::of))?
    }

    /// A message into the agent, whole (D291): pending in the chat at once,
    /// gone from it when the conversation brings it back. Its id names it
    /// in the snapshot; `None` when the chat is not attached.
    pub fn chat_send(&self, host: String, session: u64, text: String) -> Option<u64> {
        self.chat_send_with_pictures(host, session, text.clone(), text, Vec::new())
    }

    /// A message with pictures (D361, D365): `shown` is what its pending
    /// row says — the text with an `[Image #N]` for each picture — and
    /// `text` what is typed into the agent, each picture's path pasted at
    /// its `at`. The pictures are uploaded first (`chat_upload`).
    pub fn chat_send_with_pictures(
        &self,
        host: String,
        session: u64,
        shown: String,
        text: String,
        pictures: Vec<ChatPicture>,
    ) -> Option<u64> {
        let incarnation = self.incarnation(&host, session);
        let attachments = pictures
            .into_iter()
            .map(|picture| Attachment { at: picture.at, path: WirePath::from(picture.path.as_str()) })
            .collect();
        self.with_link_value(&host, |link| link.chat_send(SessionId(session), incarnation, shown, text, attachments))?
    }

    /// A picture for the session's agent, to the session's host (D364):
    /// in pieces, one after the other. Blocks until the last is answered —
    /// the interface calls it from a background thread, as it does
    /// dictation.
    pub fn chat_upload(&self, host: String, session: u64, name: String, bytes: Vec<u8>) -> ChatUpload {
        if bytes.len() as u64 > UPLOAD_MAX {
            return ChatUpload::TooLarge;
        }
        let Some(client) = self.with_link_value(&host, crate::host::HostLink::client).flatten() else {
            return ChatUpload::Failed;
        };
        // The daemon's name for this upload among the connection's: a new
        // one per call, as no two of them overlap on one phone's link
        // unless the interface uploads two pictures at once.
        static UPLOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let upload = UPLOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let size = bytes.len() as u64;
        let mut offset = 0;
        // One piece at a time, about a second of the link's pace each:
        // the chat waits behind no more than that (D458).
        let begun = std::time::Instant::now();
        loop {
            let allowed = molf_core::upload::on_the_way(offset as u64, begun.elapsed()).min(UPLOAD_PIECE);
            let end = (offset + allowed).min(bytes.len());
            let piece = Upload {
                session: SessionId(session),
                upload,
                name: name.clone(),
                size,
                offset: offset as u64,
                bytes: bytes[offset..end].to_vec(),
            };
            match client.call_blocking(Call::Upload(piece), PIECE_WAIT) {
                CallResult::Ok if end < bytes.len() => offset = end,
                CallResult::Uploaded { path } => return ChatUpload::Uploaded { path: path.display() },
                CallResult::Error(error) if error.code == ErrorCode::TooLarge => return ChatUpload::TooLarge,
                other => {
                    tracing::warn!(session, "a picture not uploaded: {other:?}");
                    return ChatUpload::Failed;
                }
            }
        }
    }

    /// Send again, a message refused or not taken: one not taken has Enter
    /// pressed on what the agent's input holds first, and stays the message
    /// it was, on its way again (D448); a refused one, or one that Enter did
    /// not take, goes as a new message. The id it goes by now; `None` when
    /// the chat is not attached or the message is not stopped on its way.
    pub fn chat_retry(&self, host: String, session: u64, pending: u64) -> Option<u64> {
        let incarnation = self.incarnation(&host, session);
        self.with_link_value(&host, |link| link.chat_retry(SessionId(session), incarnation, pending))?
    }

    /// A refused message, or one not taken, put away.
    pub fn chat_forget(&self, host: String, session: u64, pending: u64) {
        self.with_link(&host, |link| link.chat_forget(SessionId(session), pending));
    }

    /// Stops the agent's turn: Esc into it, as in its terminal.
    pub fn chat_interrupt(&self, host: String, session: u64) {
        let escape = KeyInput { key: "escape".into(), mods: 0, text: None, action: KeyAction::Press };
        self.input(&host, session, InputEvent::Key(escape));
    }

    /// The answer to the question `question` (`ChatQuestion::id`), D293.
    /// A question already gone is no question: nothing happens.
    pub fn chat_answer(&self, host: String, session: u64, question: String, allow: bool) {
        self.with_link(&host, |link| link.chat_answer(SessionId(session), question, allow));
    }

    /// The text line sent whole (D291): the daemon pastes it and presses
    /// Enter itself, so the network cannot split the two. A refusal comes
    /// as the notice `InputRejected`.
    pub fn submit(&self, host: String, session: u64, text: String) {
        let incarnation = self.incarnation(&host, session);
        self.with_link(&host, |link| link.submit(SessionId(session), incarnation, text));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use molf_core::chat::TAKE_WITHIN;
    use molf_proto::{AgentState, ChatLive};

    use super::*;

    #[test]
    fn the_phone_exposes_the_shared_groups_and_their_current_call() {
        let mut store = ChatStore::default();
        let mut items =
            vec![ChatItem::Assistant { text: "start".into() }, ChatItem::Thinking { text: "thinking".into() }];
        for n in 0..12 {
            items.push(ChatItem::Tool {
                id: n.to_string(),
                name: "Bash".into(),
                summary: "grep -rn\n src".into(),
                detail: vec![],
            });
            if n != 11 {
                items.push(ChatItem::Result { id: n.to_string(), text: "result".into(), error: n == 3 });
            }
        }
        store.apply(true, 100, items, ChatLive::default());
        let snapshot = ChatSnapshot::of(&store);
        assert_eq!(snapshot.rows.len(), 2);
        let ChatRow::Activity { group } = &snapshot.rows[1] else { panic!("activity expected") };
        assert_eq!(group.number, 101);
        assert_eq!(group.counts, [ChatActivityCount { kind: ChatToolKind::Commands, count: 12 }]);
        assert_eq!(group.failed, 1);
        assert_eq!(group.current, Some(124));
        assert_eq!(group.items.len(), 13, "thinking folded, results attached to their calls");
        assert!(
            matches!(&group.items[12], ChatActivityItem::Tool { summary, output: None, .. } if summary == "grep -rn src")
        );
        store.apply(
            false,
            125,
            vec![ChatItem::Result { id: "11".into(), text: "done".into(), error: false }],
            ChatLive::default(),
        );
        let snapshot = ChatSnapshot::of(&store);
        let ChatRow::Activity { group } = &snapshot.rows[1] else { panic!("activity expected") };
        assert_eq!(group.current, None);
        assert!(matches!(&group.items[12], ChatActivityItem::Tool { output: Some(text), .. } if text == "done"));
    }

    #[test]
    fn a_message_the_agent_did_not_take_is_shown_with_its_way_out() {
        let mut store = ChatStore::default();
        store.apply(true, 0, Vec::new(), ChatLive::default());
        let now = Instant::now();
        store.agent(Some(AgentState::Present), now);
        let id = store.send("hello".into());
        store.delivered(id, now);
        assert_eq!(ChatSnapshot::of(&store).pending[0].state, ChatSendState::Delivered);
        assert!(store.expire(now + TAKE_WITHIN));
        assert_eq!(
            ChatSnapshot::of(&store).pending,
            [ChatPending { id, text: "hello".into(), state: ChatSendState::NotTaken }]
        );
    }
}
