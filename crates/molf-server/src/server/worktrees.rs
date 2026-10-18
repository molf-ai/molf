//! The worktree calls (D315, D317, D332, D351): `git` takes its time, so each runs on
//! a thread of its own and answers through the outbox, as `Transcribe`
//! does; the connection's own thread goes on carrying keystrokes.

use std::sync::Arc;

use molf_proto::{Call, CallError, CallResult, WorktreeFailure};

use super::Connection;
use crate::{contain::contain, hub::Hub, worktrees};

impl Connection {
    /// `None`: the thread answers.
    pub(super) fn worktree(&self, id: u32, call: Call) -> Option<CallResult> {
        let hub = Arc::clone(&self.hub);
        let outbox = self.outbox.clone();
        let spawned = std::thread::Builder::new().name("worktree".into()).spawn(move || {
            // git's output read: a shape not foreseen ends the call, not the
            // daemon (D343).
            let result = contain("worktree", || answer(&hub, call).unwrap_or_else(CallResult::WorktreeRefused))
                .unwrap_or_else(|| CallResult::Error(CallError::failed("the daemon failed at this worktree call")));
            outbox.reply(id, result);
        });
        match spawned {
            Ok(_) => None,
            Err(error) => Some(CallResult::Error(CallError::failed(format!("no thread for the request: {error}")))),
        }
    }
}

fn answer(hub: &Arc<Hub>, call: Call) -> Result<CallResult, WorktreeFailure> {
    Ok(match call {
        Call::WorktreeBases { folder } => CallResult::WorktreeBases(worktrees::bases(folder.as_path())?),
        Call::CreateWorktree(new) => CallResult::WorktreeCreated(worktrees::create(&new)?),
        Call::WorktreeState { path } => {
            let sessions = sessions_in(hub, path.as_path()).into_iter().map(|(id, _)| id).collect();
            CallResult::WorktreeState(worktrees::state(path.as_path(), sessions)?)
        }
        Call::RemoveWorktree(remove) => {
            let path = remove.path.as_path();
            let sessions = sessions_in(hub, path);
            let removed = worktrees::remove(path, remove.discard, sessions, |sessions| {
                for (session, incarnation) in sessions {
                    // One that ended meanwhile is no reason to keep the
                    // worktree.
                    if let Err(error) = hub.kill(*session, *incarnation) {
                        tracing::debug!(%session, "not stopped with its worktree: {error}");
                    }
                }
            })?;
            CallResult::WorktreeRemoved(removed)
        }
        Call::Worktrees { folders } => CallResult::Worktrees { repos: worktrees::lists(&folders) },
        Call::WorktreeFacts { folder, paths } => {
            let infos: Vec<molf_proto::SessionInfo> = hub.entries().iter().map(|entry| entry.info()).collect();
            let sessions_of = |path: &std::path::Path| worktrees::sessions_in(path, &infos).len() as u32;
            let home = hub.dirs.home.clone();
            CallResult::WorktreeFacts(worktrees::facts::facts(folder.as_path(), &paths, sessions_of, home.as_deref())?)
        }
        other => CallResult::Error(CallError::failed(format!("not a worktree call: {other:?}"))),
    })
}

/// The sessions working in the worktree at `path`, by the folder each is in.
fn sessions_in(hub: &Hub, path: &std::path::Path) -> Vec<(molf_proto::SessionId, u32)> {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let infos: Vec<molf_proto::SessionInfo> = hub.entries().iter().map(|entry| entry.info()).collect();
    worktrees::sessions_in(&path, &infos)
}
