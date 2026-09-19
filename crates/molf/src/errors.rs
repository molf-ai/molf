//! From a wire error to words (L5).
//!
//! The daemon sends a code and typed details; the sentence comes from this
//! catalogue, chosen here. `CallError::message` is a diagnostic for a log or
//! for explicitly opened details — it is never parsed and never the label.

use molf_proto::{CallError, ErrorCode, RefusedReason};

use crate::t;

pub fn describe(error: &CallError) -> String {
    match error.code {
        ErrorCode::NoSuchSession => t!("error-no-such-session"),
        ErrorCode::StaleIncarnation => t!("error-stale-incarnation"),
        ErrorCode::Stale => t!("error-stale"),
        ErrorCode::Conflict => t!("error-conflict"),
        ErrorCode::Missing => t!("error-missing"),
        ErrorCode::TooLarge => t!("error-too-large"),
        ErrorCode::Unsupported => t!("error-unsupported"),
        ErrorCode::Failed => t!("error-failed"),
        ErrorCode::Refused => match error.reason() {
            Some(RefusedReason::Busy) => t!("error-refused-busy"),
            Some(RefusedReason::QueueFull) => t!("error-refused-queue-full"),
            Some(RefusedReason::ProjectExists) => t!("error-refused-project-exists"),
            Some(RefusedReason::NotADirectory) => t!("error-refused-not-a-directory"),
            Some(RefusedReason::OutsideRoot) => t!("error-refused-outside-root"),
            Some(RefusedReason::NothingToCommit) => t!("error-refused-nothing-to-commit"),
            Some(RefusedReason::Conflicted) => t!("error-refused-conflicted"),
            Some(RefusedReason::SessionRunning) => t!("error-refused-session-running"),
            Some(RefusedReason::ShuttingDown) => t!("error-refused-shutting-down"),
            Some(RefusedReason::Observer) => t!("error-refused-observer"),
            _ => t!("error-refused"),
        },
        // Whether it happened is not known. Said as such: not as a success,
        // and not as something to try again.
        ErrorCode::Unknown => t!("error-unknown"),
    }
}

/// Why an edit of a settings file did not happen (S10): never shown as saved.
pub fn describe_settings(error: &molf_settings::ApplyError) -> String {
    use molf_settings::ApplyError;
    match error {
        ApplyError::Conflict(_) => t!("settings-conflict"),
        ApplyError::Broken(problem) => t!("settings-broken", line = problem.line, column = problem.column),
        ApplyError::Invalid(_) => t!("settings-invalid"),
        ApplyError::Edit(_) => t!("settings-invalid"),
        ApplyError::Io(_) => t!("settings-write-failed"),
    }
}
