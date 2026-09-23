//! Dictation in the window (V1–V5): one recording at a time, for the
//! terminal it was started in, stopped or cancelled from anywhere.
//!
//! The shell owns it because the recording outlives the focus: the person
//! may switch tabs while speaking, and the second press of the key — in
//! whichever terminal — stops the one recording there is. The text goes to
//! the terminal the first press was in, by the address taken then (V2),
//! the way a paste that waits for an answer keeps its address (T5).

use std::thread;

use futures::channel::oneshot;
use gpui::{ClipboardItem, Context, WeakEntity};
use molf_proto::SessionId;
use molf_voice::{Error, Recorder, gemini::Request, wav};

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
    /// Everything the request needs, read at the start: a missing key is
    /// said before a minute is spoken into nothing.
    request: Request,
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
        let voice = &self.settings().voice;
        let request = match Request::from_settings(voice) {
            Ok(request) => request,
            Err(error) => return self.notice(describe(&error), cx),
        };
        let recorder = match Recorder::start(&voice.record) {
            Ok(recorder) => recorder,
            Err(error) => return self.notice(describe(&error), cx),
        };
        self.voice.generations += 1;
        let generation = self.voice.generations;
        self.voice.active =
            Some(Dictation { phase: Phase::Recording, target, request, recorder: Some(recorder), generation });
        cx.notify();
    }

    /// Stop the recorder and send what it heard. The stop waits for the
    /// process to close its stream and the request waits for the service,
    /// so both happen on a thread of their own; the text comes back through
    /// the foreground executor.
    pub fn stop_dictation(&mut self, cx: &mut Context<Self>) {
        let Some(dictation) = self.voice.active.as_mut().filter(|dictation| dictation.phase == Phase::Recording) else {
            return;
        };
        let Some(recorder) = dictation.recorder.take() else { return };
        dictation.phase = Phase::Transcribing;
        let (request, generation) = (dictation.request.clone(), dictation.generation);
        cx.notify();

        let (sender, receiver) = oneshot::channel();
        let spawned = thread::Builder::new().name("molf-voice".into()).spawn(move || {
            let result = recorder.stop().and_then(|pcm| {
                eprintln!("dictation: {:.1} s of audio to {}", wav::seconds(&pcm), request.model);
                request.transcribe(&wav::wrap(&pcm))
            });
            let _ = sender.send(result);
        });
        if let Err(error) = spawned {
            self.voice.active = None;
            return self.notice(describe(&Error::Transport(error.to_string())), cx);
        }
        cx.spawn(async move |this, cx| {
            let result =
                receiver.await.unwrap_or_else(|_| Err(Error::Transport("the transcription thread ended".into())));
            let _ = this.update(cx, |shell, cx| shell.dictated(generation, result, cx));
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

    fn dictated(&mut self, generation: u64, result: Result<String, Error>, cx: &mut Context<Self>) {
        // Cancelled, or cancelled and started again: this text is nobody's.
        if self.voice.active.as_ref().map(|dictation| dictation.generation) != Some(generation) {
            return;
        }
        let Some(dictation) = self.voice.active.take() else { return };
        cx.notify();
        match result {
            Err(error) => self.notice(describe(&error), cx),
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

/// What to say for each way it can go wrong. The details in slots are the
/// recorder's stderr and the service's message: not ours to translate.
fn describe(error: &Error) -> String {
    match error {
        Error::NoApiKey => t!("voice-no-api-key"),
        Error::RecorderStart(detail) => t!("voice-recorder-failed", detail = detail.as_str()),
        Error::RecorderExited(detail) => t!("voice-recorder-exited", detail = detail.as_str()),
        Error::TooLong => t!("voice-too-long"),
        Error::Transport(detail) => t!("voice-failed", detail = detail.as_str()),
        // The status is a code, not a count: shown as it is.
        Error::Service { status, message } => {
            t!("voice-refused", status = status.to_string(), detail = message.as_str())
        }
    }
}
