//! From a wire error to words.
//!
//! The daemon sends a code and typed details; the sentence comes from this
//! catalogue, chosen here. `CallError::message` is a diagnostic for a log —
//! it is never parsed and never the label.

use molf_proto::{CallError, ErrorCode, RefusedReason, VoiceFailure};

use crate::t;

pub fn describe(error: &CallError) -> String {
    describe_on(error, None)
}

/// [`describe`], naming `computer` where the sentence is about its daemon
/// or says nothing of where: a toast tells where it happened (D217, D258).
/// `None` with one computer, where "the daemon" says it all.
pub fn describe_on(error: &CallError, computer: Option<&str>) -> String {
    match error.code {
        ErrorCode::NoSuchSession => t!("error-no-such-session"),
        ErrorCode::StaleIncarnation => t!("error-stale-incarnation"),
        ErrorCode::Stale => t!("error-stale"),
        ErrorCode::Missing => t!("error-missing"),
        ErrorCode::TooLarge => t!("error-too-large"),
        ErrorCode::Unsupported => match computer {
            Some(computer) => t!("error-unsupported-on", computer = computer),
            None => t!("error-unsupported"),
        },
        // `Transcribe` says why in its own terms (V6); the details in slots
        // are the service's words, quoted, not ours to translate.
        ErrorCode::Failed => match error.voice_failure() {
            Some(VoiceFailure::NoApiKey) => match computer {
                Some(computer) => t!("voice-no-api-key-on", computer = computer),
                None => t!("voice-no-api-key"),
            },
            Some(VoiceFailure::Disabled) => match computer {
                Some(computer) => t!("voice-disabled-on", computer = computer),
                None => t!("voice-disabled"),
            },
            Some(VoiceFailure::TooLong) => t!("voice-too-long"),
            Some(VoiceFailure::Transport { message }) => t!("voice-failed", detail = message.as_str()),
            Some(VoiceFailure::Refused { status, message }) => {
                // The status is a code, not a count: shown as it is.
                t!("voice-refused", status = status.to_string(), detail = message.as_str())
            }
            None => match computer {
                Some(computer) => t!("error-failed-on", computer = computer),
                None => t!("error-failed"),
            },
        },
        ErrorCode::Refused => match error.reason() {
            Some(RefusedReason::Busy) => t!("error-refused-busy"),
            Some(RefusedReason::QueueFull) => t!("error-refused-queue-full"),
            Some(RefusedReason::SessionRunning) => t!("error-refused-session-running"),
            Some(RefusedReason::ProgramRunning) => t!("error-refused-program-running"),
            Some(RefusedReason::ShuttingDown) => match computer {
                Some(computer) => t!("error-refused-shutting-down-on", computer = computer),
                None => t!("error-refused-shutting-down"),
            },
            Some(RefusedReason::Observer) => t!("error-refused-observer"),
            Some(RefusedReason::LocalOnly) => t!("error-refused-local-only"),
            Some(RefusedReason::NetDisabled) => t!("error-refused-net-disabled"),
            Some(RefusedReason::PairingClosed) => t!("error-refused-pairing-closed"),
            Some(RefusedReason::NoSuchDevice) => t!("error-refused-no-such-device"),
            Some(RefusedReason::NoAddress) => t!("error-refused-no-address"),
            Some(RefusedReason::Ended) => t!("error-refused-ended"),
            _ => t!("error-refused"),
        },
        // Whether it happened is not known. Said as such: not as a success,
        // and not as something to try again.
        ErrorCode::Unknown => t!("error-unknown"),
    }
}
