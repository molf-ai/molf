//! Dictation: what turns a press of the key into text in the terminal, apart
//! from the window itself (V1–V5 in `docs/spec/voice.md`).
//!
//! Three parts, each testable on its own, split between the two processes
//! (D101): the recorder — the default microphone, open until it is told to
//! stop (`record`, behind the `microphone` feature: it links the audio
//! stack) — and the WAV the recording becomes (`wav`) are the window's,
//! where the microphone is; the one request to the speech
//! service (`gemini`, behind the `service` feature: it links an HTTP client
//! and its TLS) is the daemon's, which holds the provider and its key and
//! answers `Transcribe` for any client. The other provider, `whisper`, is
//! a model on the daemon's own machine, in a Python process the daemon
//! keeps (D385). The configuration is the request's
//! own: the daemon translates its settings into it, so this crate does not
//! know where they are kept.

#[cfg(feature = "service")]
pub mod gemini;
#[cfg(feature = "microphone")]
pub mod play;
#[cfg(feature = "microphone")]
pub mod record;
pub mod wav;
#[cfg(feature = "service")]
pub mod whisper;

#[cfg(feature = "microphone")]
pub use record::Recorder;

/// The sample rate the recording is brought to and the WAV declares. 16 kHz is
/// what speech models are trained on; more is bytes for nothing.
pub const SAMPLE_RATE: u32 = 16_000;

/// The most audio one inline request carries: the service takes 20 MB of
/// request, base64 grows it by a third, and a WAV at 16 kHz s16 mono is
/// 32 KB a second — so about seven and a half minutes, with room for the JSON
/// around it.
pub const MAX_AUDIO_BYTES: usize = 14 * 1024 * 1024;

/// The environment variable the daemon reads when `voice.gemini.api_key` is
/// null: what Google's own tools read. Outside `gemini` so a test of a
/// client can tell whether the daemon beside it has a key without linking
/// the request.
pub const API_KEY_VARIABLE: &str = "GEMINI_API_KEY";

/// What went wrong, one variant per thing a person can be told. The words
/// are the window's: it owns the catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Neither `voice.gemini.api_key` in daemon.json nor `GEMINI_API_KEY` in
    /// the daemon's environment is set.
    NoApiKey,
    /// The system has no microphone to record from.
    NoMicrophone,
    /// The microphone could not be opened, with what the audio stack said.
    MicrophoneOpen(String),
    /// The microphone went away before anything was heard.
    MicrophoneLost(String),
    /// What was heard could not be turned into the service's 16 kHz: the
    /// microphone was fine, the arithmetic was not.
    Convert(String),
    /// A recording of nothing but zeros: the microphone is muted, or the
    /// system does not let this process hear it (macOS asks per app).
    Silence,
    /// More than `MAX_AUDIO_BYTES`.
    TooLong,
    /// The request could not be sent or the reply could not be read.
    Transport(String),
    /// The service refused: HTTP status and the message it gave.
    Service { status: u16, message: String },
    /// The local recogniser's Python could not be started (D386): the
    /// command as run, and what the system said.
    NoPython { command: String, message: String },
    /// That Python has no faster-whisper, or one that does not import.
    NoWhisper { command: String, message: String },
    /// The whisper model could not be downloaded or loaded.
    NoModel { model: String, message: String },
    /// The local recogniser failed at a recording, or stopped: its words.
    Recogniser(String),
}
