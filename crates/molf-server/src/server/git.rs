//! The git calls of the Changes panel (D300). The watch is this
//! connection's (`git::watch`); every other call goes to a thread of its
//! own — a status is milliseconds, a push the network, a suggestion a
//! model — and is answered through the outbox, as `Transcribe` is. The
//! connection's thread goes on carrying keystrokes meanwhile.

use std::time::Instant;

use molf_proto::{Call, CallError, CallResult};

use super::Connection;
use crate::{
    contain::contain,
    git::{self, Repo},
};

impl Connection {
    /// `None` when a thread took the work: the reply is its.
    pub(super) fn git(&mut self, id: u32, call: Call) -> Option<CallResult> {
        let session = match &call {
            Call::GitWatch { sessions, focused } => {
                self.git_watch.set(&self.hub, &self.outbox, sessions.clone(), focused.clone());
                return Some(CallResult::Ok);
            }
            Call::GitStatus { session }
            | Call::GitDiff { session, .. }
            | Call::GitCommit { session, .. }
            | Call::GitPush { session }
            | Call::GitPrDraft { session }
            | Call::GitPr { session, .. }
            | Call::GitSuggest { session } => *session,
            _ => unreachable!("only git calls come here"),
        };
        let entry = match self.hub.find(session) {
            Ok(entry) => entry,
            Err(error) => return Some(CallResult::Error(error)),
        };
        // The folder as of the call: a `cd` after it does not move a commit
        // already asked for.
        let cwd = entry.meta.lock().unwrap().cwd.cwd().to_path_buf();
        let (hub, outbox, kicker) = (self.hub.clone(), self.outbox.clone(), self.git_watch.kicker());
        let changes = matches!(call, Call::GitCommit { .. } | Call::GitPush { .. } | Call::GitPr { .. });
        let spawned = std::thread::Builder::new().name("git".into()).spawn(move || {
            let started = Instant::now();
            // What git prints is read here: a shape this reader did not
            // foresee ends the call, not the daemon (D343).
            let result = contain("git", || {
                let env = git::session_env(&hub, &cwd);
                match call {
                    Call::GitStatus { .. } => CallResult::GitStatus(git::state(&cwd, env)),
                    call => Repo::open(&cwd, env).and_then(|repo| answer(&repo, call)).unwrap_or_else(|failure| {
                        tracing::info!(session = %session, ?failure, "git call failed");
                        CallResult::Error(CallError::git(failure))
                    }),
                }
            })
            .unwrap_or_else(|| CallResult::Error(CallError::failed("the daemon failed at this git call")));
            if changes {
                tracing::info!(session = %session, elapsed = ?started.elapsed(), "git call done");
                // The watch tells the window what the commit or the push
                // changed now, not at its next look.
                kicker.kick(session);
            }
            outbox.reply(id, result);
        });
        match spawned {
            Ok(_) => None,
            Err(error) => Some(CallResult::Error(CallError::failed(format!("no thread for git: {error}")))),
        }
    }
}

fn answer(repo: &Repo, call: Call) -> Result<CallResult, molf_proto::GitFailure> {
    Ok(match call {
        Call::GitDiff { path, from, .. } => CallResult::GitDiff(repo.diff(&path, from.as_deref())?),
        Call::GitCommit { message, all, .. } => CallResult::GitCommitted { commit: repo.commit(&message, all)? },
        Call::GitPush { .. } => CallResult::GitPushed { upstream: repo.push()? },
        Call::GitPrDraft { .. } => {
            let (title, body) = repo.pr_draft()?;
            CallResult::GitPrDraft { title, body }
        }
        Call::GitPr { title, body, draft, .. } => {
            let (url, existed) = repo.pr(&title, &body, draft)?;
            CallResult::PullRequest { url, existed }
        }
        Call::GitSuggest { .. } => CallResult::Text { text: repo.suggest()? },
        _ => unreachable!("status and watch are answered before"),
    })
}
