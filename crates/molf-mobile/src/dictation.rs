//! Dictation from the phone (MB12): Kotlin records, the core gathers the
//! PCM, and the daemon of the session's host turns it into text.

use std::sync::atomic::Ordering;

use molf_proto::{Call, CallResult, InputEvent, SessionId};

use crate::api::Core;

/// A recording under way.
pub(crate) struct Dictation {
    host: String,
    session: u64,
    pcm: Vec<u8>,
}

/// How long the speech service may take for one recording.
const TRANSCRIBE_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

#[uniffi::export]
impl Core {
    /// The microphone opened for `session`: the address is taken now (V2),
    /// whatever is in front when it ends.
    pub fn dictation_start(&self, host: String, session: u64) {
        *self.inner.dictation.lock().unwrap() = Some(Dictation { host, session, pcm: Vec::new() });
    }

    /// PCM s16le, mono, 16 kHz, as the daemon expects (V3). Returns the
    /// level of this chunk, 0–1 by RMS, for the meter. The ceiling of one
    /// request is 14 MiB, and what is over it is dropped.
    pub fn dictation_feed(&self, pcm: Vec<u8>) -> f32 {
        let level = rms(&pcm);
        if let Some(dictation) = self.inner.dictation.lock().unwrap().as_mut() {
            let room = molf_voice::MAX_AUDIO_BYTES.saturating_sub(dictation.pcm.len() + 44);
            dictation.pcm.extend_from_slice(&pcm[..pcm.len().min(room)]);
        }
        level
    }

    /// Seconds recorded so far.
    pub fn dictation_seconds(&self) -> f32 {
        self.inner.dictation.lock().unwrap().as_ref().map_or(0.0, |d| molf_voice::wav::seconds(&d.pcm))
    }

    /// Thrown away: nothing is sent.
    pub fn dictation_discard(&self) {
        *self.inner.dictation.lock().unwrap() = None;
        self.inner.discards.fetch_add(1, Ordering::AcqRel);
    }

    /// Stop and send: the WAV goes to the daemon of the session's host,
    /// and the text into the session as one paste (V4, V6). Blocks for
    /// the service — the interface calls from a background thread and
    /// shows its spinner meanwhile.
    pub fn dictation_stop(&self) {
        let Some(Dictation { host, session, pcm }) = self.inner.dictation.lock().unwrap().take() else { return };
        let discards = self.inner.discards.load(Ordering::Acquire);
        let listener = self.inner.listener.clone();
        let done = |text: String, delivered: bool, notice: &str| {
            listener.dictation_done(host.clone(), session, text, delivered, notice.to_string());
        };
        let audio = molf_voice::wav::wrap(&pcm);
        let Some(client) = self.with_link_value(&host, crate::host::HostLink::client).flatten() else {
            return done(String::new(), false, "voice_failed");
        };
        let answer = client.call_blocking(Call::Transcribe { audio }, TRANSCRIBE_WAIT);
        if self.inner.discards.load(Ordering::Acquire) != discards {
            return;
        }
        match answer {
            CallResult::Text { text } if text.trim().is_empty() => done(String::new(), false, "voice_nothing_heard"),
            CallResult::Text { text } => {
                // Into the session the recording began in (V2); gone
                // meanwhile, the text is the interface's to keep.
                let incarnation = self.with_link_value(&host, |link| link.incarnation(SessionId(session))).flatten();
                match incarnation {
                    Some(incarnation) => {
                        client.input(
                            SessionId(session),
                            incarnation,
                            InputEvent::Paste { data: text.clone().into_bytes() },
                        );
                        done(text, true, "");
                    }
                    None => done(text, false, "voice_terminal_gone"),
                }
            }
            CallResult::Error(error) => {
                let notice = match error.voice_failure() {
                    Some(molf_proto::VoiceFailure::NoApiKey) => "voice_no_api_key",
                    Some(molf_proto::VoiceFailure::TooLong) => "voice_too_long",
                    Some(molf_proto::VoiceFailure::Refused { .. }) => "voice_refused",
                    _ => "voice_failed",
                };
                tracing::warn!("dictation refused: {error}");
                done(String::new(), false, notice);
            }
            _ => done(String::new(), false, "voice_failed"),
        }
    }
}

/// The loudness of a chunk of PCM s16le, 0–1: the meter's reading (V5).
fn rms(pcm: &[u8]) -> f32 {
    let samples = pcm.len() / 2;
    if samples == 0 {
        return 0.0;
    }
    let sum: f64 = pcm
        .chunks_exact(2)
        .map(|b| {
            let s = i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0;
            s * s
        })
        .sum();
    ((sum / samples as f64).sqrt() as f32 * 4.0).min(1.0)
}
