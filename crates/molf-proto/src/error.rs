//! Why a call was not carried out (PR8).
//!
//! A code and typed details, never a sentence: the window picks the words from
//! its own catalogue by the code (L5), and `message` is a diagnostic for a log
//! or an explicitly opened "details" — it is not parsed and not shown as the
//! label. It never carries terminal input, output or a raw prompt (ST14).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NoSuchSession,
    /// The session exists, but the process is already another one.
    StaleIncarnation,
    /// The base of a document, HEAD/index or the worktree's identity moved;
    /// nothing was done.
    Stale,
    /// `expected_revision` of the settings did not match; nothing was written.
    Conflict,
    /// The file, folder or source is absent. Not the same as empty.
    Missing,
    TooLarge,
    /// An unknown call, a capability this build lacks, or a format it cannot
    /// read.
    Unsupported,
    /// Known, and not allowed right now; `details.reason` says why.
    Refused,
    /// It ran and it failed. The outcome is known.
    Failed,
    /// Whether the mutation took effect cannot be established. The one code
    /// after which nothing may be retried automatically.
    #[serde(other)]
    Unknown,
}

/// Machine-readable reasons behind `Refused`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
    ProjectExists,
    NotADirectory,
    /// The path escapes the root it was opened under (V12).
    OutsideRoot,
    /// Nothing is staged, or the message is empty.
    NothingToCommit,
    /// A merge or rebase is in progress; there is no merge editor (G4).
    Conflicted,
    SessionRunning,
    ShuttingDown,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct ErrorDetails {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RefusedReason>,
    /// For `stale`, `conflict` and `stale_incarnation`: what the caller
    /// believed and what is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
    /// For `too_large`: which limit, and how much it allows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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

    pub fn mismatch(code: ErrorCode, expected: impl ToString, actual: impl ToString) -> Self {
        Self {
            code,
            details: Some(ErrorDetails {
                expected: Some(expected.to_string()),
                actual: Some(actual.to_string()),
                ..Default::default()
            }),
            message: None,
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Failed).with_message(message)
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
