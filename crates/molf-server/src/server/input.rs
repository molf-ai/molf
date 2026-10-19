//! Input: keys, text, pastes, the mouse and focus, with no reply but a
//! refusal (PR12), and the size that follows whoever typed last (MB3).

use std::sync::{Arc, atomic::Ordering};

use molf_proto::{CallError, ErrorCode, Input, InputEvent, RefusedReason, SessionId, Update};
use molf_session::InputError;

use super::Connection;
use crate::{convert, entry::Entry};

impl Connection {
    /// The session, from this connection's own attachments when it has one:
    /// input comes at typing speed, and every keystroke need not wait for
    /// the list's lock.
    fn entry(&self, session: SessionId) -> Result<Arc<Entry>, CallError> {
        match self.attachments.get(&session) {
            Some(attachment) => Ok(attachment.entry.clone()),
            None => self.hub.find(session),
        }
    }

    /// Input has no reply; its failures still have a voice (PR12).
    fn reject(&mut self, update: Option<Update>) {
        if let Some(update) = update {
            self.outbox.update(update);
        }
    }

    pub(super) fn input(&mut self, input: Input) {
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
        let answers = matches!(
            &input.3,
            InputEvent::Key(key) if key.action != molf_proto::KeyAction::Release
        ) || matches!(&input.3, InputEvent::Text { .. } | InputEvent::Paste { .. });
        // The size follows whoever typed last (MB3): a showing of another
        // size takes the pty over with its first key, and gives it back the
        // same way. The other showings see a full screen of the new size.
        // Typing only — a window gaining focus, a pointer passing over it,
        // a key let go do not make it the last (research/remote-ssh §4):
        // every change of width leaves a copy of an agent's frame in the
        // history, and two windows side by side would trade it on every
        // glance.
        if answers && let Some(attachment) = self.attachments.get(&session_id).filter(|a| !a.observer) {
            let (cols, rows) = {
                let meta = entry.meta.lock().unwrap();
                (meta.cols, meta.rows)
            };
            if (cols, rows) != (attachment.cols, attachment.rows) {
                self.hub.resize(&entry, attachment.cols, attachment.rows);
            }
        }
        if matches!(&input.3, InputEvent::Focus { focused: true }) {
            entry.mark_active();
        }
        if answers {
            entry.last_typist.store(self.client, Ordering::Release);
            self.hub.typed_into(&entry);
            // And the program's questions about colours follow it the same
            // way: whoever types is who starts the next program (T11).
            if let Some(theme) = self.theme
                && entry.theme_of.load(Ordering::Acquire) != self.client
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
                // (DM12): the picture changed although the program printed
                // nothing, and only then is it worth a frame of its own. At
                // the bottom the echo marks the session itself. Marked here
                // regardless, a pass another session's output starts now
                // would draw it with the echo not yet printed, and the pace
                // after that picture would hold the echo back a frame:
                // measured, 18 ms from keystroke to screen instead of 2 (D94),
                // and a p99 of 16 ms beside a busy session (research/perf).
                if !entry.published().screen.scrollback.at_bottom() {
                    entry.dirty.store(true, Ordering::Release);
                    self.hub.request_pump();
                }
            }
            Err(InputError::QueueFull) => self.reject(reject(CallError::refused(RefusedReason::QueueFull))),
            Err(InputError::TooLarge) => self.reject(reject(CallError::new(ErrorCode::TooLarge))),
            Err(InputError::Exited) => self.reject(reject(CallError::refused(RefusedReason::Ended))),
        }
    }
}
