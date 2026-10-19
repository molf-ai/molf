//! The chat (D292, D293): who shows which session's conversation, reading
//! its transcript on while somebody does, the question its agent waits on,
//! and the answer to it.
//!
//! Lock order: an entry's `meta` before its `chat`, and nothing is taken
//! while `chat` is held; updates are worked out under it and sent after.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use molf_proto::{AgentState, CallError, ChatAsk, ErrorCode, SessionId, Update};

use super::Hub;
use crate::{
    chat::{
        tail::{self, Read},
        transcript,
    },
    contain::contain,
    entry::Entry,
};

/// How often a transcript somebody watches is looked at again. The agent
/// writes a block when it is complete, and the person is a network away:
/// a quarter of a second is not what they wait on.
pub const TAIL_EVERY: Duration = Duration::from_millis(250);

/// Tools whose question is not "may I": a question with choices of its
/// own, a plan to approve. Answered in the terminal (D293).
const ASKED_IN_TERMINAL: &[&str] = &["AskUserQuestion", "ExitPlanMode"];

static ASKS: AtomicU64 = AtomicU64::new(1);

impl Hub {
    /// `ChatAttach`: the conversation so far goes out as a reset, and every
    /// change after it.
    pub fn chat_attach(&self, client: u64, session: SessionId) -> Result<(), CallError> {
        let entry = self.find(session)?;
        // What the agent said may have come before the chat was ever asked
        // for — a session a restarted daemon brought back with its run
        // (D296): the conversation is taken from the agent now.
        self.chat_follow_agent(&entry, None);
        let updates = {
            let mut chat = entry.chat.lock().unwrap();
            chat.add_viewer(client);
            chat.updates(session)
        };
        self.chat_send(updates);
        // The transcript is read at once, not at the next look.
        self.chat_wake.raise();
        Ok(())
    }

    pub fn chat_detach(&self, client: u64, session: SessionId) {
        if let Ok(entry) = self.find(session) {
            entry.chat.lock().unwrap().remove_viewer(client);
        }
    }

    /// A client that left shows nothing any more.
    pub(super) fn chat_forget(&self, client: u64, entries: &[Arc<Entry>]) {
        for entry in entries {
            entry.chat.lock().unwrap().remove_viewer(client);
        }
    }

    fn chat_send(&self, updates: Vec<(u64, Update)>) {
        for (client, update) in updates {
            self.send_to(client, update);
        }
    }

    /// What the session's agent says now, into its chat: where its
    /// conversation is, and whether a question is still open. Called after
    /// every change of the agent; `asked` is the question a hook just
    /// brought.
    pub(super) fn chat_follow_agent(&self, entry: &Entry, asked: Option<ChatAsk>) {
        let (conversation, waiting, effort) = {
            let meta = entry.meta.lock().unwrap();
            let waiting = meta.agent.info().is_some_and(|agent| agent.state == AgentState::Waiting);
            let conversation = meta
                .agent
                .conversation()
                .map(|c| crate::chat::Conversation { id: c.id.clone(), transcript: c.transcript.clone() });
            (conversation, waiting, meta.agent.effort().map(str::to_string))
        };
        let (updates, read) = {
            let mut chat = entry.chat.lock().unwrap();
            let started_over = chat.set_conversation(conversation);
            let mut changed = started_over;
            changed |= chat.set_effort(effort);
            match asked {
                Some(ask) => changed |= chat.set_ask(Some(ask)),
                // Answered, here or in the terminal, or the turn went on.
                None if !waiting => changed |= chat.set_ask(None),
                None => {}
            }
            let updates = if changed { chat.updates(entry.id) } else { Vec::new() };
            (updates, started_over && chat.has_viewers())
        };
        self.chat_send(updates);
        if read {
            self.chat_wake.raise();
        }
    }

    /// The question a `PermissionRequest` hook brought, as the chat shows
    /// it.
    pub(super) fn chat_ask(tool: &str, input: &serde_json::Value) -> ChatAsk {
        ChatAsk {
            id: format!("ask-{}", ASKS.fetch_add(1, Ordering::Relaxed)),
            tool: tool.to_string(),
            summary: transcript::summary(tool, input),
            detail: transcript::detail(tool, input),
            answerable: !ASKED_IN_TERMINAL.contains(&tool),
        }
    }

    /// `ChatAnswer` (D293): the answer to the open question, as the keys
    /// that give it in the terminal — Enter on the dialog's first choice
    /// ("Yes"), Esc for "No". Only to the question asked now: keys sent
    /// after the dialog has gone would land in the agent's prompt.
    pub fn chat_answer(&self, session: SessionId, ask: &str, allow: bool) -> Result<(), CallError> {
        let entry = self.find(session)?;
        let open = entry.chat.lock().unwrap().ask().is_some_and(|open| open.id == ask && open.answerable);
        if !open {
            return Err(CallError::new(ErrorCode::Stale).with_message("not the question asked now"));
        }
        let live = entry.live().filter(|s| s.is_alive()).ok_or_else(|| CallError::new(ErrorCode::Missing))?;
        let key = if allow { "enter" } else { "escape" };
        live.input_key(&molf_session::Key::press(key, 0))
            .map_err(|_| CallError::refused(molf_proto::RefusedReason::Ended))?;
        // Answered: the agent goes on, as after a key typed at it (S8).
        self.typed_into(&entry);
        self.chat_follow_agent(&entry, None);
        Ok(())
    }

    /// Wakes the tail: a transcript to read now.
    pub fn wait_for_chat(&self, due: Option<Instant>) {
        self.chat_wake.wait(due);
    }

    /// One look at every transcript somebody watches: what was written
    /// since goes to its watchers. Returns whether anybody watches at all.
    pub fn chat_tail_once(&self) -> bool {
        let mut watching = false;
        for entry in self.entries() {
            // A transcript is the agent's writing: a line this reader did
            // not foresee ends the reading of it, not the daemon (D343). Its
            // chat keeps what it had and is read no further — the bytes up
            // to the line are counted read — until the agent names its
            // conversation again.
            match contain("chat", || self.tail(&entry)) {
                Some(looked) => watching |= looked,
                None => {
                    entry.chat.clear_poison();
                    entry.chat.lock().unwrap().set_conversation(None);
                }
            }
        }
        watching
    }

    /// One look at `entry`'s transcript, if somebody watches it.
    fn tail(&self, entry: &Entry) -> bool {
        let Some(mut from) = entry.chat.lock().unwrap().read_from() else { return false };
        let mut changed = false;
        // Until caught up: a first read of a long transcript is a few
        // chunks, and goes out as one update.
        loop {
            match tail::read(&from) {
                Read::Bytes { at, bytes } => {
                    let whole = bytes.len() < tail::CHUNK;
                    let mut chat = entry.chat.lock().unwrap();
                    changed |= chat.take(&from.transcript, at, &bytes);
                    match chat.read_from() {
                        Some(next) if !whole && next.transcript == from.transcript => from = next,
                        _ => break,
                    }
                }
                Read::Shrunk => {
                    entry.chat.lock().unwrap().restart();
                    changed = true;
                    break;
                }
                Read::Missing | Read::Nothing => break,
            }
        }
        if changed {
            let updates = entry.chat.lock().unwrap().updates(entry.id);
            self.chat_send(updates);
        }
        true
    }
}
