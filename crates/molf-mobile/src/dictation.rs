//! Dictation from the phone (MB12): Kotlin records, the core gathers the
//! PCM, and a daemon turns it into text — the one chosen for it, else the
//! session's own, else any that can (D203).

use molf_proto::{Call, CallResult, InputEvent, SessionId};

use molf_core::provider::{self, Candidate, Capability, Choice};

use crate::{
    api::Core,
    types::{Notice, RunsOn},
};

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
    /// Runs on (D203, D214): `host` turns every dictation into text from
    /// now on; `None` lets the core choose again. Kept with the hosts.
    pub fn set_voice_host(&self, host: Option<String>) {
        let write = {
            let mut stored = self.inner.stored.lock();
            stored.voice_host = host;
            self.inner.snapshot(&stored)
        };
        self.inner.write(write);
        self.inner.listener.hosts_changed();
    }

    /// Who turns a dictation into a session of `host` into text: the rule
    /// is the core's and the window's (`molf_core::provider`, D255) —
    /// the host chosen under Runs on, else `host` itself, else the first
    /// that hears. `None`: nobody would, and the microphone is not offered.
    pub fn dictation_host(&self, host: String) -> Option<String> {
        let chosen = self.inner.stored.lock().voice_host.clone();
        provider::provider(Capability::Voice, chosen.as_ref(), Some(&host), &self.candidates())
    }

    /// The line under Runs on in the phone's settings (D214): `None` while
    /// there is nothing to choose from — voice on in fewer than two
    /// hosts, and nothing chosen (D255) — and then there is no row.
    pub fn runs_on(&self) -> Option<RunsOn> {
        let chosen = self.inner.stored.lock().voice_host.clone();
        let name = |id: String| self.hosts().into_iter().find(|h| h.id == id).map_or(id, |h| h.name);
        Some(match provider::choice(Capability::Voice, chosen.as_ref(), &self.candidates())? {
            Choice::Automatic => RunsOn::Automatic,
            Choice::There(id) => RunsOn::There { name: name(id) },
            Choice::Away(id) => RunsOn::Away { name: name(id) },
            Choice::Off(id) => RunsOn::Off { name: name(id) },
        })
    }

    /// The microphone opened for `session`: the address is taken now (V2),
    /// whatever is in front when it ends.
    pub fn dictation_start(&self, host: String, session: u64) {
        // The hearer loads its model while the person speaks (D387); the
        // answer is of no interest — a failure is met again at the stop,
        // and said then.
        if let Some(listening) = self
            .dictation_host(host.clone())
            .and_then(|h| self.with_link_value(&h, crate::host::HostLink::client).flatten())
        {
            listening.request_with(Call::PrepareTranscribe, |_| {});
        }
        *self.inner.dictation.lock() = Some(Dictation { host, session, pcm: Vec::new() });
    }

    /// PCM s16le, mono, 16 kHz, as the daemon expects (V3). Returns the
    /// level of this chunk, 0–1 by RMS, for the meter. The ceiling of one
    /// request is 14 MiB, and what is over it is dropped.
    pub fn dictation_feed(&self, pcm: Vec<u8>) -> f32 {
        let level = rms(&pcm);
        if let Some(dictation) = self.inner.dictation.lock().as_mut() {
            let room = molf_voice::MAX_AUDIO_BYTES.saturating_sub(dictation.pcm.len() + 44);
            dictation.pcm.extend_from_slice(&pcm[..pcm.len().min(room)]);
        }
        level
    }

    /// Seconds recorded so far.
    pub fn dictation_seconds(&self) -> f32 {
        self.inner.dictation.lock().as_ref().map_or(0.0, |d| molf_voice::wav::seconds(&d.pcm))
    }

    /// Thrown away: nothing is sent.
    pub fn dictation_discard(&self) {
        *self.inner.dictation.lock() = None;
    }

    /// Stop and send: the WAV goes to the daemon of the session's host,
    /// and the text into the session as one paste (V4, V6). Blocks for
    /// the service — the interface calls from a background thread and
    /// shows its spinner meanwhile.
    pub fn dictation_stop(&self) {
        let Some(Dictation { host, session, pcm }) = self.inner.dictation.lock().take() else { return };
        let listener = self.inner.listener.clone();
        let audio = molf_voice::wav::wrap(&pcm);
        // Heard by the host chosen for it (D203); the text goes into the
        // session, on its own host.
        let hearer = self.dictation_host(host.clone());
        // What the hearer's daemon refuses is said with its name when
        // there are several (D258) — it need not be the session's.
        let daemon_on = hearer.as_ref().and_then(|hearer| {
            let hosts = self.hosts();
            (hosts.len() > 1).then(|| hosts.into_iter().find(|c| &c.id == hearer).map(|c| c.name)).flatten()
        });
        let done = |text: String, delivered: bool, notice: Option<Notice>| {
            listener.dictation_done(host.clone(), session, text, delivered, notice, daemon_on.clone());
        };
        let Some(listening) = hearer.and_then(|h| self.with_link_value(&h, crate::host::HostLink::client).flatten())
        else {
            return done(String::new(), false, Some(Notice::VoiceFailed));
        };
        match listening.call_blocking(Call::Transcribe { audio }, TRANSCRIBE_WAIT) {
            CallResult::Text { text } if text.trim().is_empty() => {
                done(String::new(), false, Some(Notice::VoiceNothingHeard))
            }
            CallResult::Text { text } => {
                // Into the session the recording began in (V2); gone
                // meanwhile, the text is the interface's to keep.
                let incarnation = self.incarnation(&host, session);
                let client = self.with_link_value(&host, crate::host::HostLink::client).flatten();
                match incarnation.zip(client) {
                    Some((incarnation, client)) => {
                        client.input(
                            SessionId(session),
                            incarnation,
                            InputEvent::Paste { data: text.clone().into_bytes() },
                        );
                        done(text, true, None);
                    }
                    None => done(text, false, Some(Notice::VoiceTerminalGone)),
                }
            }
            CallResult::Error(error) => {
                let notice = match error.voice_failure() {
                    Some(molf_proto::VoiceFailure::NoApiKey) => Notice::VoiceNoApiKey,
                    Some(molf_proto::VoiceFailure::Disabled) => Notice::VoiceDisabled,
                    Some(molf_proto::VoiceFailure::TooLong) => Notice::VoiceTooLong,
                    Some(molf_proto::VoiceFailure::Refused { .. }) => Notice::VoiceRefused,
                    // The local recogniser's troubles (D386) are the host's
                    // to fix; the phone says that dictation failed, and the
                    // daemon's log and its settings page say why.
                    Some(
                        molf_proto::VoiceFailure::Transport { .. }
                        | molf_proto::VoiceFailure::NoPython { .. }
                        | molf_proto::VoiceFailure::NoWhisper { .. }
                        | molf_proto::VoiceFailure::NoModel { .. }
                        | molf_proto::VoiceFailure::Recogniser { .. },
                    )
                    | None => Notice::VoiceFailed,
                };
                tracing::warn!("dictation refused: {error}");
                done(String::new(), false, Some(notice));
            }
            _ => done(String::new(), false, Some(Notice::VoiceFailed)),
        }
    }
}

impl Core {
    /// Every paired host, in the order they were paired, as the rule
    /// of who carries out a service sees it. `stored` and `links` are not
    /// held together (see `Inner`).
    fn candidates(&self) -> Vec<Candidate<String>> {
        let ids: Vec<String> = self.inner.stored.lock().hosts.iter().map(|h| h.fingerprint.clone()).collect();
        ids.into_iter()
            .map(|id| {
                self.with_link_value(&id, |link| link.candidate(id.clone())).unwrap_or(Candidate {
                    key: id,
                    connected: false,
                    voice: false,
                })
            })
            .collect()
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
