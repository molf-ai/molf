//! `Transcribe`: the recording goes to the speech service on a thread of
//! its own, and the answer comes back through the outbox (V6, V8).

use molf_proto::{CallError, CallResult, VoiceFailure};

use super::Connection;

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

/// What the speech request could not do, as the protocol says it (V6). The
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
    /// `None` when the thread took the work: the reply is its.
    pub(super) fn transcribe(&self, id: u32, audio: Vec<u8>) -> Option<CallResult> {
        // Refused here rather than by the service: a request this big is a
        // mistake, and the service's answer to it would be slower and less
        // clear.
        if audio.len() > molf_voice::MAX_AUDIO_BYTES {
            return Some(CallResult::Error(CallError::voice(VoiceFailure::TooLong)));
        }
        // Seconds at the service: on a thread, not on this connection's,
        // which has keystrokes to carry meanwhile. The key is read now, so a
        // key added to daemon.json since the last request counts.
        let voice = self.hub.config().voice;
        // Off in daemon.json (V8): a client that heard so never asks; one
        // that did not is told, not served.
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
