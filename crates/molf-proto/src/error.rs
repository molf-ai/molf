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
    /// `FileBegin` while `files` is `false` in daemon.json (D315).
    FilesDisabled,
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
}

/// Why `UnlockKeyring` did not open the keyring (D330). Typed, so the window
/// picks its own words — or none: a prompt the person closed is their
/// answer, not an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum KeyringFailure {
    /// The person closed the keyring's own window.
    Dismissed,
    /// There is no keyring on the daemon's machine.
    NoKeyring,
    /// The window was answered, and the keyring is locked all the same.
    StillLocked,
    /// The keyring's own error, quoted.
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ErrorDetails {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RefusedReason>,
    /// For `failed` from `Transcribe`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<VoiceFailure>,
    /// For `failed` from `UnlockKeyring`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyring: Option<KeyringFailure>,
    /// For `stale` and `stale_incarnation`: the incarnation or the history
    /// revision the caller believed, and the one that is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<u64>,
    /// For `program_running`: the program's process name, so the question
    /// says what a yes ends (D302). A name the kernel keeps, not its
    /// command line: arguments may hold anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallError {
    pub code: ErrorCode,
    /// Boxed: rare, and every `Result` that can fail with a `CallError`
    /// carries its size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Box<ErrorDetails>>,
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
            details: Some(Box::new(ErrorDetails { reason: Some(reason), ..Default::default() })),
            message: None,
        }
    }

    /// `Kill` with `if_idle` found `program` in the foreground.
    pub fn program_running(program: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::Refused,
            details: Some(Box::new(ErrorDetails {
                reason: Some(RefusedReason::ProgramRunning),
                program: Some(program.into()),
                ..Default::default()
            })),
            message: None,
        }
    }

    pub fn mismatch(code: ErrorCode, expected: impl Into<u64>, actual: impl Into<u64>) -> Self {
        Self {
            code,
            details: Some(Box::new(ErrorDetails {
                expected: Some(expected.into()),
                actual: Some(actual.into()),
                ..Default::default()
            })),
            message: None,
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Failed).with_message(message)
    }

    pub fn voice(failure: VoiceFailure) -> Self {
        Self {
            code: ErrorCode::Failed,
            details: Some(Box::new(ErrorDetails { voice: Some(failure), ..Default::default() })),
            message: None,
        }
    }

    pub fn keyring(failure: KeyringFailure) -> Self {
        Self {
            code: ErrorCode::Failed,
            details: Some(Box::new(ErrorDetails { keyring: Some(failure), ..Default::default() })),
            message: None,
        }
    }

    pub fn keyring_failure(&self) -> Option<&KeyringFailure> {
        self.details.as_ref().and_then(|d| d.keyring.as_ref())
    }

    pub fn voice_failure(&self) -> Option<&VoiceFailure> {
        self.details.as_ref().and_then(|d| d.voice.as_ref())
    }

    pub fn reason(&self) -> Option<RefusedReason> {
        self.details.as_ref().and_then(|d| d.reason)
    }

    pub fn program(&self) -> Option<&str> {
        self.details.as_ref().and_then(|d| d.program.as_deref())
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
