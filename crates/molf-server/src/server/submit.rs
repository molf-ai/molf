//! `Submit` (D291): who may send a message into a session now. The queue
//! that delivers it, paste and Enter, is `crate::submit`.

use std::sync::{Arc, atomic::Ordering};

use molf_proto::{AgentState, Attachment, CallError, CallResult, ErrorCode, RefusedReason, SessionId};
use molf_session::Session;

use super::Connection;
use crate::{entry::Entry, submit};

impl Connection {
    /// `None`: the answer follows once the Enter is queued.
    pub(super) fn submit(
        &mut self,
        id: u32,
        session: SessionId,
        incarnation: u32,
        text: String,
        attachments: Vec<Attachment>,
    ) -> Option<CallResult> {
        if let Err(error) = submit::check(&text, &attachments) {
            return Some(CallResult::Error(error));
        }
        let (entry, live) = match self.submittable(session, incarnation) {
            Ok(found) => found,
            Err(error) => return Some(CallResult::Error(error)),
        };
        // What typing does, but the size: a chat or a field under the
        // terminal is no showing of the screen, and the size stays with
        // whoever showed it last (MB3).
        entry.last_typist.store(self.client, Ordering::Release);
        entry.mark_active();
        let outbox = self.outbox.clone();
        let agent = {
            let mut meta = entry.meta.lock().unwrap();
            if meta.agent.idle() {
                meta.queue.awaiting_turn = true;
            }
            meta.agent.run().is_some()
        };
        let hub = self.hub.clone();
        let target = entry.clone();
        let job = submit::Job {
            session: live,
            settle: submit::settle(self.hub.timing.submit_settle, text.len()),
            picture_wait: self.hub.timing.submit_picture,
            text,
            attachments,
            gate: None,
            // An agent's input line is watched until the message left it
            // (D440): a toolbar command right behind it must not join it.
            confirm: agent.then_some(self.hub.timing.submit_confirm),
            answer: Box::new(move |result| {
                if !matches!(result, CallResult::Ok) {
                    target.meta.lock().unwrap().queue.awaiting_turn = false;
                    hub.drain_queue(&target);
                }
                outbox.reply(id, result);
            }),
        };
        submit::queue(&entry.submits, job);
        None
    }

    /// The session and its process, if a message may go in now: the same
    /// checks as a keystroke's, and one more — an agent that waits for an
    /// answer would take the message's Enter for one.
    fn submittable(&self, session: SessionId, incarnation: u32) -> Result<(Arc<Entry>, Arc<Session>), CallError> {
        let entry = self.hub.find(session)?;
        if self.hub.accounts().claude.shown.lock().unwrap().moves.iter().any(|m| m.session == session) {
            return Err(CallError::refused(RefusedReason::Busy));
        }
        let current = entry.incarnation();
        if current != incarnation {
            return Err(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current));
        }
        if self.attachments.get(&session).is_some_and(|a| a.observer) {
            return Err(CallError::refused(RefusedReason::Observer));
        }
        let Some(live) = entry.live().filter(|s| s.is_alive()) else {
            return Err(CallError::refused(RefusedReason::Ended));
        };
        let asking = entry.meta.lock().unwrap().agent.info().is_some_and(|agent| agent.state == AgentState::Waiting);
        if asking {
            return Err(CallError::refused(RefusedReason::AgentAsking));
        }
        Ok((entry, live))
    }
}
