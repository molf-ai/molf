//! `Transcribe`: the recording comes in pieces like a file, goes to
//! the speech service on a thread of its own, and the answer comes back
//! through the outbox.

use molf_proto::{CallError, CallResult, VoiceFailure};

use super::{
    Connection,
    uploads::{Incoming, Recording, next_upload, no_upload},
};

/// Recordings one connection may have on their way at once. A person
/// dictates one at a time, and the settings' trial may run beside it; each
/// is held in memory, megabytes of it, so the count is what bounds a client
/// that begins recordings and never ends them.
const RECORDINGS: usize = 2;

/// The request `voice` describes, with the key from the environment when
/// the section leaves it null. Translated here: the settings are the
/// daemon's, and `molf-voice` does not know them.
fn transcription(voice: &molf_settings::daemon::Voice) -> Result<molf_voice::gemini::Request, molf_voice::Error> {
    use molf_settings::daemon::VoiceMode;
    use molf_voice::gemini::{Mode, Request, api_key};
    Ok(Request {
        api_key: api_key(voice.gemini.api_key.as_deref())?,
        model: voice.gemini.model.clone(),
        mode: match voice.mode {
            VoiceMode::Smart => Mode::Smart,
            VoiceMode::Verbatim => Mode::Verbatim,
        },
        languages: voice.languages.clone(),
        vocabulary: voice.vocabulary.clone(),
    })
}

/// What the speech request could not do, as the protocol says it. The
/// microphone's failures never reach here: the microphone is the window's.
fn voice_error(error: molf_voice::Error) -> CallError {
    use molf_voice::Error;
    match error {
        Error::NoApiKey => CallError::voice(VoiceFailure::NoApiKey),
        Error::TooLong => CallError::voice(VoiceFailure::TooLong),
        Error::Transport(message) => CallError::voice(VoiceFailure::Transport { message }),
        Error::Service { status, message } => CallError::voice(VoiceFailure::Refused { status, message }),
        Error::MicrophoneOpen(message) | Error::MicrophoneLost(message) | Error::Convert(message) => {
            CallError::failed(message)
        }
        Error::NoMicrophone | Error::Silence => CallError::failed("the microphone is the window's"),
    }
}

impl Connection {
    /// Refused before a byte of it is sent, where it can be: over a slow
    /// link the recording is the expensive part.
    pub(super) fn audio_begin(&mut self, size: u64) -> CallResult {
        // Refused here rather than by the service: a request this big is a
        // mistake, and the service's answer to it would be slower and less
        // clear. And it bounds what a client makes the daemon hold.
        if size > molf_voice::MAX_AUDIO_BYTES as u64 {
            return CallResult::Error(CallError::voice(VoiceFailure::TooLong));
        }
        // Off in daemon.json: a client that heard so never asks; one
        // that did not is told, not served.
        if !self.hub.config().voice.enabled {
            return CallResult::Error(CallError::voice(VoiceFailure::Disabled));
        }
        // One more than may be: the oldest goes, not the new one. Refusing
        // the new one would leave a client that lost track of a recording
        // unable to dictate until it reconnects; this way only what it
        // forgot is lost, and its pieces are answered "no such upload".
        let mut recordings: Vec<u64> = self
            .uploads
            .iter()
            .filter_map(|(number, incoming)| matches!(incoming, Incoming::Audio(_)).then_some(*number))
            .collect();
        if recordings.len() >= RECORDINGS {
            recordings.sort_unstable();
            for oldest in &recordings[..=recordings.len() - RECORDINGS] {
                self.uploads.remove(oldest);
            }
        }
        let audio = next_upload();
        self.uploads.insert(audio, Incoming::Audio(Recording::of(size as usize)));
        CallResult::AudioBegun { audio }
    }

    /// `None` when the thread took the work: the reply is its.
    pub(super) fn transcribe(&mut self, id: u32, audio: u64) -> Option<CallResult> {
        let audio = match self.uploads.remove(&audio) {
            Some(Incoming::Audio(recording)) => match recording.finish() {
                Ok(audio) => audio,
                Err(error) => return Some(CallResult::Error(CallError::failed(error))),
            },
            Some(Incoming::File(_)) => return Some(CallResult::Error(CallError::failed("not a recording"))),
            None => return Some(CallResult::Error(no_upload())),
        };
        // Seconds at the service: on a thread, not on this connection's,
        // which has keystrokes to carry meanwhile. The key is read now, so a
        // key added to daemon.json since the last request counts.
        let voice = self.hub.config().voice;
        // Switched off while the recording was on its way.
        if !voice.enabled {
            return Some(CallResult::Error(CallError::voice(VoiceFailure::Disabled)));
        }
        let outbox = self.outbox.clone();
        let spawned = std::thread::Builder::new().name("transcribe".into()).spawn(move || {
            let text = transcription(&voice).and_then(|request| {
                let started = std::time::Instant::now();
                let text = request.transcribe(&audio);
                tracing::info!(
                    model = %request.model,
                    audio_bytes = audio.len(),
                    elapsed = ?started.elapsed(),
                    ok = text.is_ok(),
                    "transcribed"
                );
                text
            });
            outbox.reply(
                id,
                match text {
                    Ok(text) => CallResult::Text { text },
                    Err(error) => CallResult::Error(voice_error(error)),
                },
            );
        });
        match spawned {
            Ok(_) => None,
            Err(error) => Some(CallResult::Error(CallError::failed(format!("no thread for the request: {error}")))),
        }
    }
}
