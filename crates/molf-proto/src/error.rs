//! Why a call was not carried out (PR8).
//!
//! A code and typed details, never a sentence: the window picks the words from
//! its own catalogue by the code (L5), and `message` is a diagnostic for a log
//! or an explicitly opened "details" — it is not parsed and not shown as the
//! label. It never carries terminal input, output or a raw prompt (ST14).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NoSuchSession,
    /// The session exists, but the process is already another one.
    StaleIncarnation,
    /// The rows a selection named have shifted since it was made (T5);
    /// nothing was read.
    Stale,
    /// The folder is absent. Not the same as empty.
    Missing,
    /// A paste larger than the pty's input queue will ever take (PR5).
    TooLarge,
    /// An unknown call, a capability this build lacks, or a format it cannot
    /// read.
    Unsupported,
    /// Known, and not allowed right now; `details.reason` says why.
    Refused,
    /// It ran and it failed. The outcome is known.
    Failed,
    /// Whether the mutation took effect cannot be established. The one code
    /// after which nothing may be retried automatically: the client gives it
    /// to a call whose connection closed or whose answer never came, the
    /// daemon to a request whose answerer left.
    Unknown,
}

/// Machine-readable reasons behind `Refused`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusedReason {
    Busy,
    QueueFull,
    /// Another GUI process holds the seat (A4).
    GuiAlreadyRegistered,
    /// `OpenWindow` with no GUI to open it.
    NoGui,
    /// An observer tried to resize, scroll or type (DM10).
    Observer,
    SessionRunning,
    /// `Kill` with `if_idle`: a program other than a shell at its prompt is
    /// in the foreground; `details.program` names it.
    ProgramRunning,
    ShuttingDown,
    /// A call only a window of the daemon's own machine may make: one not
    /// on the phone's list (spec/mobile.md MB5, the remote client's
    /// allow-list), or the seat asked for by a window afar (D234). Not
    /// "remote": that word is another host by `ssh`; the phone's
    /// network is `net` (`net.*` in daemon.json, `NetDisabled`, D250).
    LocalOnly,
    /// `OpenPairing` while `net.enabled` is `false` in daemon.json.
    NetDisabled,
    /// `Pair` with no window open, or with the wrong secret. A phone the
    /// daemon already knows may pair again (D130).
    PairingClosed,
    /// `RevokeDevice` for a fingerprint nobody has.
    NoSuchDevice,
    /// `OpenPairing` while no named interface has an address to listen on.
    NoAddress,
    /// Input into a session whose process has ended (D217): its own reason,
    /// so the window can say which session, rather than "it failed".
    Ended,
    /// `Submit` while the session's agent waits for the person — a
    /// permission, a question (D291): the message's Enter would answer it.
    AgentAsking,
}

/// Why `Transcribe` gave no text (V6). Typed, so the window picks its own
/// words; the messages inside are the transport's and the service's, quoted
/// as details — they are not ours to translate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum VoiceFailure {
    /// Neither `voice.gemini.api_key` in daemon.json nor the daemon's
    /// environment names a key.
    NoApiKey,
    /// `voice.enabled` in daemon.json is off (V8): a client that heard
    /// that voice is off never asks, so this is for one that did not.
    Disabled,
    /// More audio than one request carries.
    TooLong,
    /// The request could not be sent or the reply not read.
    Transport { message: String },
    /// The service answered with a refusal: its HTTP status and its words.
    Refused { status: u16, message: String },
    /// The local recogniser's Python could not be started (D386):
    /// `command` as run, `message` what the system said.
    NoPython { command: String, message: String },
    /// That Python has no faster-whisper, or one that does not import.
    NoWhisper { command: String, message: String },
    /// The whisper model could not be downloaded or loaded.
    NoModel { model: String, message: String },
    /// The local recogniser failed at the recording, or stopped.
    Recogniser { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ErrorDetails {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RefusedReason>,
    /// For `failed` from `Transcribe`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<Box<VoiceFailure>>,
    /// For `failed` from a git call (D302). This and `voice` are boxed:
    /// every `Result` that can fail with a `CallError` carries its size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<Box<crate::git::GitFailure>>,
    /// For `stale` and `stale_incarnation`: the incarnation or the history
    /// revision the caller believed, and the one that is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<u64>,
    /// For `program_running`: its command line, or its name when the command
    /// line cannot be read. Data, shown quoted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<Box<str>>,
    /// For `failed` from an integration call (D400); boxed as `git` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration: Option<Box<crate::integrations::IntegrationFailure>>,
    /// For `failed` from `StopPort` (D430); boxed as `git` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<Box<crate::session::PortFailure>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallError {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<ErrorDetails>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl CallError {
    pub fn new(code: ErrorCode) -> Self {
        Self { code, details: None, message: None }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn refused(reason: RefusedReason) -> Self {
        Self {
            code: ErrorCode::Refused,
            details: Some(ErrorDetails { reason: Some(reason), ..Default::default() }),
            message: None,
        }
    }

    pub fn mismatch(code: ErrorCode, expected: impl Into<u64>, actual: impl Into<u64>) -> Self {
        Self {
            code,
            details: Some(ErrorDetails {
                expected: Some(expected.into()),
                actual: Some(actual.into()),
                ..Default::default()
            }),
            message: None,
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Failed).with_message(message)
    }

    pub fn voice(failure: VoiceFailure) -> Self {
        Self {
            code: ErrorCode::Failed,
            details: Some(ErrorDetails { voice: Some(Box::new(failure)), ..Default::default() }),
            message: None,
        }
    }

    pub fn voice_failure(&self) -> Option<&VoiceFailure> {
        self.details.as_ref().and_then(|d| d.voice.as_deref())
    }

    pub fn git(failure: crate::git::GitFailure) -> Self {
        Self {
            code: ErrorCode::Failed,
            details: Some(ErrorDetails { git: Some(Box::new(failure)), ..Default::default() }),
            message: None,
        }
    }

    pub fn git_failure(&self) -> Option<&crate::git::GitFailure> {
        self.details.as_ref().and_then(|d| d.git.as_deref())
    }

    pub fn integration(failure: crate::integrations::IntegrationFailure) -> Self {
        Self {
            code: ErrorCode::Failed,
            details: Some(ErrorDetails { integration: Some(Box::new(failure)), ..Default::default() }),
            message: None,
        }
    }

    pub fn integration_failure(&self) -> Option<&crate::integrations::IntegrationFailure> {
        self.details.as_ref().and_then(|d| d.integration.as_deref())
    }

    pub fn port(failure: crate::session::PortFailure) -> Self {
        Self {
            code: ErrorCode::Failed,
            details: Some(ErrorDetails { port: Some(Box::new(failure)), ..Default::default() }),
            message: None,
        }
    }

    pub fn port_failure(&self) -> Option<&crate::session::PortFailure> {
        self.details.as_ref().and_then(|d| d.port.as_deref())
    }

    pub fn reason(&self) -> Option<RefusedReason> {
        self.details.as_ref().and_then(|d| d.reason)
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.code)?;
        if let Some(reason) = self.reason() {
            write!(f, " ({reason:?})")?;
        }
        if let Some(message) = &self.message {
            write!(f, ": {message}")?;
        }
        Ok(())
    }
}

impl std::error::Error for CallError {}
