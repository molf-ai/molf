//! Dictation in the window (V1–V5): one recording at a time, for the
//! terminal it was started in, stopped or cancelled from anywhere.
//!
//! The shell owns it because the recording outlives the focus: the person
//! may switch tabs while speaking, and the second press of the key — in
//! whichever terminal — stops the one recording there is. The text goes to
//! the terminal the first press was in, by the address taken then (V2),
//! the way a paste that waits for an answer keeps its address (T5).
//!
//! The window records; the daemon recognises (D101). What leaves here is a
//! WAV in a `Transcribe` call, and what comes back is text or a typed
//! refusal — the provider, its key and the request are the daemon's.

use std::thread;

use futures::channel::oneshot;
use gpui::{ClipboardItem, Context, WeakEntity};
use molf_proto::{Call, CallResult, SessionId};
use molf_voice::{Error, Recorder, wav};

use super::{shell::Shell, terminal::TerminalView};
use crate::t;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Recording,
    Transcribing,
}

/// Where the text goes, taken when the recording starts.
#[derive(Clone)]
pub struct Target {
    pub session: SessionId,
    pub incarnation: u32,
    pub view: WeakEntity<TerminalView>,
}

pub struct Dictation {
    pub phase: Phase,
    /// The terminal the text goes to (V2).
    pub target: Target,
    /// Held while recording; taken by the thread that stops it.
    recorder: Option<Recorder>,
    /// Which dictation a result is for: one cancelled and one started after
    /// it must not receive the first one's text.
    generation: u64,
}

/// The shell's part: what is going on, if anything, and a counter that
/// tells a late result from a current one.
#[derive(Default)]
pub struct Voice {
    active: Option<Dictation>,
    generations: u64,
}

impl Shell {
    pub fn dictation(&self) -> Option<&Dictation> {
        self.voice.active.as_ref()
    }

    /// `voice::Dictate`: start, or stop what is recording. A press while the
    /// text is on its way does nothing — it is most likely impatience, and
    /// the text arrives in a few seconds either way.
    pub fn toggle_dictation(&mut self, target: Target, cx: &mut Context<Self>) {
        match self.voice.active.as_ref().map(|dictation| dictation.phase) {
            None => self.start_dictation(target, cx),
            Some(Phase::Recording) => self.stop_dictation(cx),
            Some(Phase::Transcribing) => {}
        }
    }

    fn start_dictation(&mut self, target: Target, cx: &mut Context<Self>) {
        // Not without the daemon: it is the daemon that recognises, and a
        // minute spoken into a recording nobody can send is a minute lost.
        if !self.connected() {
            return self.notice(t!("palette-disconnected"), cx);
        }
        let recorder = match Recorder::start(&self.settings().voice.record) {
            Ok(recorder) => recorder,
            Err(error) => return self.notice(describe(&error), cx),
        };
        self.voice.generations += 1;
        let generation = self.voice.generations;
        self.voice.active = Some(Dictation { phase: Phase::Recording, target, recorder: Some(recorder), generation });
        cx.notify();
    }

    /// Stop the recorder and send what it heard to the daemon. The stop
    /// waits for the process to close its stream, so it happens on a thread
    /// of its own; the WAV comes back through the foreground executor and
    /// goes out as a `Transcribe` call, whose answer is the text.
    pub fn stop_dictation(&mut self, cx: &mut Context<Self>) {
        let Some(dictation) = self.voice.active.as_mut().filter(|dictation| dictation.phase == Phase::Recording) else {
            return;
        };
        let Some(recorder) = dictation.recorder.take() else { return };
        dictation.phase = Phase::Transcribing;
        let generation = dictation.generation;
        cx.notify();

        let (sender, receiver) = oneshot::channel();
        let spawned = thread::Builder::new().name("molf-voice".into()).spawn(move || {
            let _ = sender.send(recorder.stop().map(|pcm| {
                tracing::debug!(seconds = wav::seconds(&pcm), "recording stopped");
                wav::wrap(&pcm)
            }));
        });
        if let Err(error) = spawned {
            return self.dictated(generation, Err(describe(&Error::Transport(error.to_string()))), cx);
        }
        cx.spawn(async move |this, cx| {
            let recorded =
                receiver.await.unwrap_or_else(|_| Err(Error::Transport("the recording thread ended".into())));
            let _ = this.update(cx, |shell, cx| match recorded {
                Err(error) => shell.dictated(generation, Err(describe(&error)), cx),
                Ok(_) if !shell.connected() => shell.dictated(generation, Err(t!("palette-disconnected")), cx),
                Ok(audio) => shell.request(Call::Transcribe { audio }, move |shell, result, cx| {
                    let outcome = match result {
                        CallResult::Text { text } => Ok(text),
                        CallResult::Error(error) => Err(crate::errors::describe(&error)),
                        _ => Err(t!("error-unknown")),
                    };
                    shell.dictated(generation, outcome, cx);
                }),
            });
        })
        .detach();
    }

    /// `voice::Cancel`: the recording is thrown away; text already on its
    /// way is dropped when it arrives.
    pub fn cancel_dictation(&mut self, cx: &mut Context<Self>) {
        let Some(mut dictation) = self.voice.active.take() else { return };
        if let Some(recorder) = dictation.recorder.take() {
            // Waits for the process to leave: not on this thread.
            let _ = thread::Builder::new().name("molf-voice-abort".into()).spawn(move || recorder.abort());
        }
        cx.notify();
    }

    /// The text, or the words for why there is none.
    fn dictated(&mut self, generation: u64, outcome: Result<String, String>, cx: &mut Context<Self>) {
        // Cancelled, or cancelled and started again: this text is nobody's.
        if self.voice.active.as_ref().map(|dictation| dictation.generation) != Some(generation) {
            return;
        }
        let Some(dictation) = self.voice.active.take() else { return };
        cx.notify();
        match outcome {
            Err(words) => self.notice(words, cx),
            Ok(text) if text.is_empty() => self.inform(t!("voice-nothing-heard"), cx),
            Ok(text) => self.insert_dictated(dictation.target, text, cx),
        }
    }

    /// Into the terminal it was for, as a paste: with the question about
    /// line breaks that a paste asks (T5). The terminal replaced meanwhile —
    /// another process behind the same tab — is not it; the text is then
    /// kept in the clipboard rather than lost.
    fn insert_dictated(&mut self, target: Target, text: String, cx: &mut Context<Self>) {
        let view = target.view.upgrade().filter(|view| view.read(cx).address() == (target.session, target.incarnation));
        // The paste asks its question in a window: the terminal's, or the
        // active one when its tab is hidden.
        let window = self.window_of_session(target.session).unwrap_or_else(|| self.active_window());
        let (Some(view), Some(handle)) = (view, self.handle(window)) else {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            return self.notice(t!("voice-terminal-gone"), cx);
        };
        // Outside the shell's update: the paste may open a dialog, which
        // updates the window.
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| view.update(cx, |view, cx| view.paste_text(text, window, cx)));
        });
    }
}

/// What to say for the window's half of it — the recorder and the WAV. The
/// detail in the slot is the recorder's stderr: not ours to translate. The
/// service's failures come back from the daemon as a `CallError` and are
/// worded in `errors::describe`.
fn describe(error: &Error) -> String {
    match error {
        Error::RecorderStart(detail) => t!("voice-recorder-failed", detail = detail.as_str()),
        Error::RecorderExited(detail) => t!("voice-recorder-exited", detail = detail.as_str()),
        Error::TooLong => t!("voice-too-long"),
        Error::Transport(detail) => t!("voice-failed", detail = detail.as_str()),
        // The daemon's half, which the window never produces.
        Error::NoApiKey | Error::Service { .. } => t!("error-failed"),
    }
}
