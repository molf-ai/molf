//! Hook-driven delivery through the same worker as Submit (D421).

use super::Hub;
use crate::{entry::Entry, submit};
use molf_proto::{Attachment, CallError, CallResult, ErrorCode, RefusedReason, SessionId};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

impl Hub {
    pub fn enqueue(
        self: &Arc<Self>,
        session: SessionId,
        incarnation: u32,
        text: String,
        attachments: Vec<Attachment>,
    ) -> Result<u64, CallError> {
        let entry = self.find(session)?;
        let id = {
            let mut meta = entry.meta.lock().unwrap();
            let current = entry.incarnation();
            if current != incarnation {
                return Err(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current));
            }
            meta.queue.enqueue(text, attachments)?
        };
        self.keep();
        self.flush_kept();
        self.changed(&entry);
        self.drain_queue(&entry);
        Ok(id)
    }

    pub fn dequeue(self: &Arc<Self>, session: SessionId, id: u64) -> Result<(), CallError> {
        let entry = self.find(session)?;
        entry.meta.lock().unwrap().queue.dequeue(id)?;
        self.keep();
        self.flush_kept();
        self.changed(&entry);
        self.drain_queue(&entry);
        Ok(())
    }

    pub(crate) fn drain_queue(self: &Arc<Self>, entry: &Arc<Entry>) {
        let Some(live) = entry.live().filter(|s| s.is_alive()) else { return };
        let (message, run, incarnation) = {
            let accounts = self.accounts.claude.shown.lock().unwrap();
            let mut meta = entry.meta.lock().unwrap();
            let idle = ready(&meta, &accounts, entry.id);
            let Some(message) = meta.queue.claim(idle) else { return };
            (message, meta.agent.run().map(str::to_owned), entry.incarnation())
        };
        let id = message.id;
        let hub = self.clone();
        let target = entry.clone();
        let pasted = Arc::new(AtomicBool::new(false));
        let partial = pasted.clone();
        let guard_hub = self.clone();
        let guard_entry = entry.clone();
        let job = submit::Job {
            session: live,
            settle: submit::settle(self.timing.submit_settle, message.text.len()),
            text: message.text,
            attachments: message.attachments,
            picture_wait: self.timing.submit_picture,
            // Only an agent's turn drains the queue: its input line is
            // watched until the message left it (D440).
            confirm: Some(self.timing.submit_confirm),
            gate: Some(Box::new(move |write| {
                let accounts = guard_hub.accounts.claude.shown.lock().unwrap();
                let meta = guard_entry.meta.lock().unwrap();
                if guard_entry.incarnation() != incarnation
                    || meta.agent.run() != run.as_deref()
                    || !ready(&meta, &accounts, guard_entry.id)
                {
                    return Err(CallError::refused(RefusedReason::Busy));
                }
                write()?;
                pasted.store(true, Ordering::Release);
                Ok(())
            })),
            answer: Box::new(move |result| {
                let delivered = matches!(result, CallResult::Ok);
                {
                    let mut meta = target.meta.lock().unwrap();
                    meta.queue.in_flight = None;
                    match result {
                        CallResult::Ok => meta.queue.items.retain(|m| m.id != id),
                        _ => {
                            meta.queue.awaiting_turn = false;
                            if let Some(message) = meta.queue.items.iter_mut().find(|m| m.id == id) {
                                message.delivery_failed = partial.load(Ordering::Acquire);
                            }
                            tracing::warn!(session = %target.id, id, "queued message was not delivered");
                        }
                    }
                }
                hub.keep();
                hub.flush_kept();
                hub.changed(&target);
                if delivered {
                    hub.drain_queue(&target);
                }
            }),
        };
        submit::queue(&entry.submits, job);
    }
}

fn ready(meta: &crate::entry::Meta, accounts: &molf_proto::Accounts, session: SessionId) -> bool {
    if meta.restoring
        || !meta.lifecycle.is_running()
        || !meta.agent.idle()
        || accounts.moves.iter().any(|m| m.session == session)
    {
        return false;
    }
    // A switch publishes the new choice before arranging its moves. The
    // hook thread must not start another turn on the old account in that gap.
    let account = accounts.account_for(meta.cwd.cwd());
    if meta.agent.running() == Some(molf_agents::Agent::Claude) && !account.is_empty() {
        return meta.agent.conversation().is_some_and(|c| {
            crate::accounts::account_of(&c.transcript)
                .is_none_or(|dir| crate::accounts::same_dir(dir, account.as_path()))
        });
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use molf_agents::{Agent, HookEvent, Signal};

    #[test]
    fn a_queued_turn_follows_the_projects_account_not_the_host_default() {
        let mut meta = crate::entry::Meta { cwd: crate::cwd::CwdTrack::new("/work/app".into()), ..Default::default() };
        for signal in [
            Signal::Started,
            Signal::Conversation { id: "c".into(), transcript: "/h/.claude-work/projects/p/c.jsonl".into() },
            Signal::Done,
        ] {
            meta.agent.apply(
                &HookEvent { session: 1, incarnation: 0, agent: Agent::Claude, run: "1-1".into(), signal },
                false,
            );
        }
        let mut accounts = molf_proto::Accounts { active: "/h/.claude".into(), ..Default::default() };
        accounts
            .folders
            .projects
            .push(molf_proto::ProjectAccount { folder: "/work/app".into(), account: "/h/.claude-work".into() });
        assert!(ready(&meta, &accounts, SessionId(1)));
        accounts.folders.projects.clear();
        assert!(!ready(&meta, &accounts, SessionId(1)), "the choice changed but the move has not started yet");
    }
}
