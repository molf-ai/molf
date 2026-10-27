//! An agent's past conversation deleted, and put back (D444): the files
//! move on a thread of their own — "Stop and delete" waits there for the
//! agent to have gone — and the answer comes through the outbox, as the
//! worktree calls' does.

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use molf_agents::Agent;
use molf_proto::{Call, CallError, CallResult, ConversationFailure, DeletedConversation, SessionId, WhichConversation};

use super::Connection;
use crate::{contain::contain, entry::Entry, hub::Hub, trash};

/// How long "Stop and delete" waits for the agent to go after the hang-up:
/// a transcript moved while its agent still writes would be written again
/// where it was, a stub of the conversation back in the list.
const GONE_WAIT: Duration = Duration::from_secs(10);

/// How long after a write to a conversation's files a delete by id takes
/// it for one an agent is in: a Claude Code this daemon cannot place — run
/// outside molf, or in a session whose hooks are not heard — writes its
/// transcript at every turn.
const QUIET: Duration = Duration::from_secs(60);

/// How long a conversation written in stays one a Claude Code no hook
/// placed in its folder may be in. Older ones of that folder are not its:
/// an agent in a conversation writes it at every turn, and refusing every
/// conversation of a folder an agent sits in kept the owner from deleting
/// any of a busy project's old ones.
const RECENT: Duration = Duration::from_secs(30 * 60);

/// The work of one call, done on its thread.
type Work = Box<dyn FnOnce(&Hub) -> Result<CallResult, ConversationFailure> + Send>;

impl Connection {
    /// `DeleteConversation` or `RestoreConversation`. `None`: the thread
    /// answers.
    pub(super) fn trash(&mut self, id: u32, call: Call) -> Option<CallResult> {
        let work: Work = match call {
            Call::DeleteConversation {
                conversation: WhichConversation::Listed { agent, id: conversation, config_dir },
            } => Box::new(move |hub| {
                let home = hub.dirs.home.clone().ok_or(ConversationFailure::NotFound)?;
                let files = trash::listed(&home, &agent, &conversation, config_dir.as_ref().map(|dir| dir.as_path()))?;
                // Picked by id from a list: no hook need know who is in
                // it, and its files say whether anyone was a moment ago.
                let since = SystemTime::now().checked_sub(QUIET).unwrap_or(SystemTime::UNIX_EPOCH);
                // A write by its own session, closed here a moment ago, is
                // no agent outside molf (the owner deleted right after Stop).
                if trash::written_since(&files, since) && !hub.closed_lately(&conversation) {
                    tracing::info!(conversation, "conversation written in within the minute: not deleted");
                    return Err(ConversationFailure::Running);
                }
                put(hub, conversation, &files)
            }),
            Call::DeleteConversation { conversation: WhichConversation::Session { session, incarnation } } => {
                self.stop_for_delete(session, incarnation)
            }
            // The Undo.
            Call::RestoreConversation { trashed } => Box::new(move |hub| {
                let home = hub.dirs.home.clone().ok_or(ConversationFailure::NotFound)?;
                trash::restore(&home, &own(hub), &trash::dir(&hub.dirs.state), &trashed)?;
                Ok(CallResult::Ok)
            }),
            other => answer(CallResult::Error(CallError::failed(format!("not a conversation call: {other:?}")))),
        };
        self.on_thread(id, work)
    }

    /// "Stop and delete": what the session's agent is in, read before the
    /// session is stopped as `Kill` stops it — the person's first wish,
    /// carried out whatever becomes of the second — and the deleting left to
    /// be done once the agent has gone.
    fn stop_for_delete(&mut self, session: SessionId, incarnation: u32) -> Work {
        let entry = match self.hub.find(session) {
            Ok(entry) => entry,
            Err(error) => return answer(CallResult::Error(error)),
        };
        let (conversation, pid) = {
            let meta = entry.meta.lock().unwrap();
            // Claude Code's only: the one agent whose conversations are
            // files the list shows (S13).
            let claude = meta.agent.running() == Some(Agent::Claude);
            let conversation = claude.then(|| meta.agent.conversation().cloned()).flatten();
            (conversation, meta.agent.run().and_then(molf_agents::run_pid))
        };
        let stopped = self.kill(session, incarnation, false);
        if matches!(stopped, CallResult::Error(_)) {
            return answer(stopped);
        }
        let Some(conversation) = conversation else {
            return Box::new(|_| Err(ConversationFailure::NoConversation));
        };
        Box::new(move |hub| {
            if !wait(GONE_WAIT, || gone(&entry, pid)) {
                return Err(ConversationFailure::DidNotStop);
            }
            let home = hub.dirs.home.clone().ok_or(ConversationFailure::NotFound)?;
            let (id, files) = trash::of_transcript(&home, &own(hub), &conversation.transcript)?;
            // No quiet minute: the write a moment ago was its own agent's,
            // and that agent has gone.
            put(hub, id, &files)
        })
    }

    fn on_thread(&self, id: u32, work: Work) -> Option<CallResult> {
        let hub = Arc::clone(&self.hub);
        let outbox = self.outbox.clone();
        let spawned = std::thread::Builder::new().name("conversation".into()).spawn(move || {
            // Another program's files: a shape not foreseen ends the call,
            // not the daemon (D343).
            let result = contain("conversation", || work(&hub).unwrap_or_else(CallResult::ConversationRefused))
                .unwrap_or_else(|| CallResult::Error(CallError::failed("the daemon failed at this conversation call")));
            outbox.reply(id, result);
        });
        match spawned {
            Ok(_) => None,
            Err(error) => Some(CallResult::Error(CallError::failed(format!("no thread for the request: {error}")))),
        }
    }
}

/// The daemon's own folders of Claude Code that a session's conversation
/// may be in though no list shows them: OpenRouter's (D459), which "Stop
/// and delete" empties of its conversation as it does an account's.
fn own(hub: &Hub) -> [PathBuf; 1] {
    [crate::openrouter::config_dir(&hub.dirs.state)]
}

/// Work that has nothing left to do but say `result`.
fn answer(result: CallResult) -> Work {
    Box::new(move |_| Ok(result))
}

/// `files` of conversation `id` into the trash, unless a session's agent
/// may be in it now.
fn put(hub: &Hub, id: String, files: &[PathBuf]) -> Result<CallResult, ConversationFailure> {
    if in_use(hub, &id, files) {
        return Err(ConversationFailure::Running);
    }
    let trashed = trash::put(&trash::dir(&hub.dirs.state), &id, files, SystemTime::now())?;
    Ok(CallResult::ConversationDeleted(DeletedConversation { id, trashed }))
}

/// Whether a listed session's agent may be in conversation `id` of `files`
/// now: one a hook placed in it, or — for a conversation written in within
/// `RECENT` — a Claude Code in a folder the conversation ran in that no
/// hook placed in any — known by its process
/// alone (no hooks: an adapter too old or unread, a shim that failed), or
/// started and not yet in one. It may have resumed this one; a transcript
/// moved from under it is written again where it was, and the Undo then
/// finds its place taken.
fn in_use(hub: &Hub, id: &str, files: &[PathBuf]) -> bool {
    // Read before any session is locked: the transcripts' heads, and
    // whether they were written in lately.
    let folders = trash::ran_in(files);
    let recent = trash::written_since(files, SystemTime::now().checked_sub(RECENT).unwrap_or(SystemTime::UNIX_EPOCH));
    hub.entries().iter().any(|entry| {
        let meta = entry.meta.lock().unwrap();
        if let Some(conversation) = meta.agent.conversation() {
            return conversation.id == id;
        }
        let unplaced = meta.agent.info().is_some_and(|agent| agent.name == Agent::Claude.name())
            && folders.contains(&crate::conversations::spelled(meta.cwd.cwd()))
            && recent;
        if unplaced {
            tracing::info!(conversation = id, session = %entry.id, "a Claude Code no hook placed is in its folder");
        }
        unplaced
    })
}

/// The stopped session's agent has gone, and its own process with it: by
/// the agent's pid when its run said one, by the session's process alone
/// otherwise.
fn gone(entry: &Entry, pid: Option<u32>) -> bool {
    pid.is_none_or(molf_platform::process::gone) && entry.live().is_none_or(|session| !session.is_alive())
}

fn wait(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
