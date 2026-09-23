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
    /// after which nothing may be retried automatically.
    ///
    /// Also what a code from a newer daemon reads as, on purpose: a reader
    /// that cannot tell what a code means cannot tell whether the call took
    /// effect either, and this is the one reading that is never wrong in a
    /// harmful direction. A separate "unrecognised" arm would have to be
    /// treated exactly like this one by every caller.
    #[serde(other)]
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
    ShuttingDown,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ErrorDetails {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RefusedReason>,
    /// For `stale` and `stale_incarnation`: the incarnation or the history
    /// revision the caller believed, and the one that is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<u64>,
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
