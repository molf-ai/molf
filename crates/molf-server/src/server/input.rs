//! Input: keys, text, pastes, the mouse and focus, with no reply but a
//! refusal (PR5), and the size that follows whoever typed last (MB3).

use std::sync::Arc;

use molf_proto::{CallError, ErrorCode, Input, InputEvent, RefusedReason, SessionId, Update};
use molf_session::InputError;

use super::Connection;
use crate::{convert, entry::Entry};

impl Connection {
    /// The session, from this connection's own attachments when it has one:
    /// input comes at typing speed, and every keystroke need not wait for
    /// the list's lock.
    pub(super) fn entry(&self, session: SessionId) -> Result<Arc<Entry>, CallError> {
        match self.attachments.get(&session) {
            Some(attachment) => Ok(attachment.entry.clone()),
            None => self.hub.find(session),
        }
    }

    /// Input has no reply; its failures still have a voice (PR5).
    fn reject(&mut self, update: Option<Update>) {
        if let Some(update) = update {
            self.outbox.update(update);
        }
    }

    /// A typist's input lands once (D361): what it sent again on a new
    /// connection because the old one broke before the daemon could say
    /// "taken" is dropped here — and said taken again, which is the answer
    /// that client missed. Whatever becomes of an input in `deliver` —
    /// typed, refused — it is taken: sent once more it would fare the same
    /// or, worse, differently.
    pub(super) fn input(&mut self, input: Input) {
        let Some(typist) = self.typist.clone() else { return self.deliver(input) };
        // Only what was typed is counted (`InputEvent::typed`). The rest
        // is never sent again, and has no number to be told old by: it is
        // taken from the connection the typist speaks through, and from an
        // older one not at all.
        if !input.event().typed() {
            return typist.if_spoken_through(self.client, || self.deliver(input));
        }
        let (session, id) = (input.session(), input.input_id());
        let upto = typist.once(session, id, || self.deliver(input));
        self.taken.insert(session, upto);
    }

    fn deliver(&mut self, input: Input) {
        let (input_id, session_id, incarnation) = (input.input_id(), input.session(), input.incarnation());
        // A key let go and a focus change carry nothing the person meant to
        // deliver: refused, they made a toast per keystroke after `exit` —
        // the Enter that ended the shell is let go a moment later (D217).
        let meant = !matches!(
            &input.3,
            InputEvent::Focus { .. }
                | InputEvent::Key(molf_proto::KeyInput { action: molf_proto::KeyAction::Release, .. })
        );
        let reject = move |error: CallError| {
            if meant {
                Some(Update::InputRejected { input_id, session: session_id, incarnation, error })
            } else {
                tracing::debug!(session = session_id.0, "input not delivered: {error}");
                None
            }
        };
        let entry = match self.entry(session_id) {
            Ok(entry) => entry,
            Err(error) => return self.reject(reject(error)),
        };
        let current = entry.incarnation();
        if current != incarnation {
            // Typed at a shell that is no longer there. It must not land in
            // the one that replaced it.
            return self.reject(reject(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current)));
        }
        if self.attachments.get(&session_id).is_some_and(|a| a.observer) {
            return self.reject(reject(CallError::refused(RefusedReason::Observer)));
        }
        let Some(session) = entry.live().filter(|s| s.is_alive()) else {
            return self.reject(reject(CallError::refused(RefusedReason::Ended)));
        };
        let answers = input.3.typed();
        // The size follows whoever typed last (MB3): a showing of another
        // size takes the pty over with its first key, and gives it back the
        // same way. The other showings see a full screen of the new size.
        // Typing only — a window gaining focus, a pointer passing over it,
        // a key let go do not make it the last (research/remote-ssh §4):
        // every change of width leaves a copy of an agent's frame in the
        // history, and two windows side by side would trade it on every
        // glance.
        if answers && let Some(attachment) = self.attachments.get(&session_id).filter(|a| !a.observer) {
            // Asked and acted on from one reading of the size: a showing
            // that named no cell is measured against the cell there is.
            let has = entry.size();
            let wants = attachment.showing.over(has);
            if has != wants {
                self.hub.resize(&entry, wants);
            }
        }
        if answers {
            entry.typed_by(self.client);
            // And the program's questions about colours follow it the same
            // way: whoever types is who starts the next program (T11).
            if let Some(theme) = self.theme
                && entry.theme_owner() != self.client
            {
                self.hub.set_theme(&entry, self.client, theme);
            }
        }
        let outcome = match input.3 {
            InputEvent::Key(key) => session.input_key(&molf_session::Key {
                key: key.key,
                mods: key.mods,
                text: key.text,
                action: convert::key_action(key.action),
            }),
            InputEvent::Text { text } => session.input_text(&text),
            InputEvent::Paste { data } => session.paste(&data),
            InputEvent::Mouse(mouse) => session.input_mouse(&convert::mouse(mouse)),
            InputEvent::Focus { focused } => session.input_focus(focused),
        };
        match outcome {
            Ok(()) => {
                // A key press takes a scrolled view back to the bottom
                // (T6): the picture changed although the program printed
                // nothing, and only then is it worth a frame of its own. At
                // the bottom the echo marks the session itself. Marked here
                // regardless, a pass another session's output starts now
                // would draw it with the echo not yet printed, and the pace
                // after that picture would hold the echo back a frame:
                // measured, 18 ms from keystroke to screen instead of 2 (D94),
                // and a p99 of 16 ms beside a busy session (research/perf).
                if !entry.published().screen.scrollback.at_bottom() {
                    entry.invalidate();
                    self.hub.request_pump();
                }
            }
            Err(InputError::QueueFull) => self.reject(reject(CallError::refused(RefusedReason::QueueFull))),
            Err(InputError::TooLarge) => self.reject(reject(CallError::new(ErrorCode::TooLarge))),
            Err(InputError::Exited) => self.reject(reject(CallError::refused(RefusedReason::Ended))),
        }
    }
}
