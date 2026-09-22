//! From a wire error to words.
//!
//! The daemon sends a code and typed details; the sentence comes from this
//! catalogue, chosen here. `CallError::message` is a diagnostic for a log —
//! it is never parsed and never the label.

use molf_proto::{CallError, ErrorCode, RefusedReason};

use crate::t;

pub fn describe(error: &CallError) -> String {
    match error.code {
        ErrorCode::NoSuchSession => t!("error-no-such-session"),
        ErrorCode::StaleIncarnation => t!("error-stale-incarnation"),
        ErrorCode::Stale => t!("error-stale"),
        ErrorCode::Missing => t!("error-missing"),
        ErrorCode::TooLarge => t!("error-too-large"),
        ErrorCode::Unsupported => t!("error-unsupported"),
        ErrorCode::Failed => t!("error-failed"),
        ErrorCode::Refused => match error.reason() {
            Some(RefusedReason::Busy) => t!("error-refused-busy"),
            Some(RefusedReason::QueueFull) => t!("error-refused-queue-full"),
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
