//! Dictation: what turns a press of the key into text in the terminal, apart
//! from the window itself (V1–V5 in `docs/plan/voice.md`).
//!
//! Three parts, each testable on its own, split between the two processes
//! (D101): the recorder — an external command that writes raw PCM until it
//! is told to stop (`record`) — and the WAV the recording becomes (`wav`)
//! are the window's, where the microphone is; the one request to the speech
//! service (`gemini`) is the daemon's, which holds the provider and its key
//! and answers `Transcribe` for any client.

pub mod gemini;
pub mod record;
pub mod wav;

pub use record::Recorder;

/// The sample rate the recorder is asked for and the WAV declares. 16 kHz is
/// what speech models are trained on; more is bytes for nothing.
pub const SAMPLE_RATE: u32 = 16_000;

/// The most audio one inline request carries: the service takes 20 MB of
/// request, base64 grows it by a third, and a WAV at 16 kHz s16 mono is
/// 32 KB a second — so about seven and a half minutes, with room for the JSON
/// around it.
pub const MAX_AUDIO_BYTES: usize = 14 * 1024 * 1024;

/// What went wrong, one variant per thing a person can be told. The words
/// are the window's: it owns the catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Neither `voice.gemini.api_key` in daemon.json nor `GEMINI_API_KEY` in
    /// the daemon's environment is set.
    NoApiKey,
    /// The recorder command is empty or could not be started.
    RecorderStart(String),
    /// The recorder stopped before it was asked, with what it said.
    RecorderExited(String),
    /// More than `MAX_AUDIO_BYTES`.
    TooLong,
    /// The request could not be sent or the reply could not be read.
    Transport(String),
    /// The service refused: HTTP status and the message it gave.
    Service { status: u16, message: String },
}
