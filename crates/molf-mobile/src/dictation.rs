//! Dictation from the phone (MB12): Kotlin records, the core gathers the
//! PCM, and a daemon turns it into text — the one chosen for it, else the
//! session's own, else any that can (D203).

use molf_proto::{Call, CallResult, InputEvent, SessionId};

use molf_core::provider::{self, Candidate, Capability, Choice};

use molf_core::activity::Voice;

use crate::{api::Core, types::RunsOn};

/// A recording under way.
pub(crate) struct Dictation {
    host: String,
    session: u64,
    pcm: Vec<u8>,
}

/// How long the speech service may take for one recording — and, before
/// that, the recording to get to the daemon.
const TRANSCRIBE_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

/// The text of a recording, from `client`'s daemon: the WAV goes in pieces
/// (`upload::recording`, D359), then the call for its text. Blocks. The
/// pieces go from a thread of their own, so that a link gone silent ends
/// the wait here as it ends the wait for the text.
///
/// Whoever gives up tells the daemon, which otherwise holds the recording
/// for as long as the phone stays connected: the wait that ran out stops
/// the pieces (`gave_up`), and a recording that got there with nobody left
/// to take its number is cancelled by the thread that sent it. The hand-off
/// has no buffer, so a number is either taken here or known there not to
/// have been.
fn transcribed(client: std::sync::Arc<molf_client::Client>, wav: Vec<u8>) -> CallResult {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (said, heard) = std::sync::mpsc::sync_channel(0);
    let gave_up = std::sync::Arc::new(AtomicBool::new(false));
    let (sender, stop) = (client.clone(), gave_up.clone());
    let spawned = std::thread::Builder::new().name("recording".into()).spawn(move || {
        let sent = futures::executor::block_on(molf_client::upload::recording(
            |call| sender.request(call),
            &wav,
            || stop.load(Ordering::Acquire),
        ));
        if let Err(std::sync::mpsc::SendError(Ok(audio))) = said.send(sent) {
            sender.send(Call::FileCancel { file: audio });
        }
    });
    if let Err(error) = spawned {
        return CallResult::Error(molf_proto::CallError::failed(format!("no thread for the recording: {error}")));
    }
    match heard.recv_timeout(TRANSCRIBE_WAIT) {
        Ok(Ok(audio)) => client.call_blocking(Call::Transcribe { audio }, TRANSCRIBE_WAIT),
        Ok(Err(error)) => CallResult::Error(error),
        Err(_) => {
            gave_up.store(true, Ordering::Release);
            CallResult::Error(
                molf_proto::CallError::new(molf_proto::ErrorCode::Unknown).with_message("no answer in time"),
            )
        }
    }
}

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
        let audio = molf_voice::wav::wrap(&pcm);
        // Heard by the host chosen for it (D203); the text goes into the
        // session, on its own host.
        let hearer = self.dictation_host(host.clone());
        // What the hearer's daemon refuses is said about the hearer, which
        // the interface names while there are several (D258) — it need
        // not be the session's host.
        let about = hearer.clone().unwrap_or_else(|| host.clone());
        let done = |text: String, delivered: bool, voice: Option<Voice>| {
            self.inner.listener.dictation_done(host.clone(), session, text, delivered);
            if let Some(voice) = voice {
                self.inner.said_of_voice(&about, voice);
            }
        };
        let Some(listening) = hearer.and_then(|h| self.with_link_value(&h, crate::host::HostLink::client).flatten())
        else {
            return done(String::new(), false, Some(Voice::Failed));
        };
        match transcribed(listening, audio) {
            CallResult::Text { text } if text.trim().is_empty() => {
                done(String::new(), false, Some(Voice::NothingHeard))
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
                    None => done(text, false, Some(Voice::TerminalGone)),
                }
            }
            CallResult::Error(error) => {
                let voice = match error.voice_failure() {
                    Some(molf_proto::VoiceFailure::NoApiKey) => Voice::NoApiKey,
                    Some(molf_proto::VoiceFailure::Disabled) => Voice::Disabled,
                    Some(molf_proto::VoiceFailure::TooLong) => Voice::TooLong,
                    Some(molf_proto::VoiceFailure::Refused { .. }) => Voice::Refused,
                    Some(molf_proto::VoiceFailure::Transport { .. }) | None => Voice::Failed,
                };
                tracing::warn!("dictation refused: {error}");
                done(String::new(), false, Some(voice));
            }
            _ => done(String::new(), false, Some(Voice::Failed)),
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
