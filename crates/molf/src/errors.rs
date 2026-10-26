//! From a wire error to words.
//!
//! The daemon sends a code and typed details; the sentence comes from this
//! catalogue, chosen here. `CallError::message` is a diagnostic for a log —
//! it is never parsed and never the label. The window's own half of a
//! dictation — the microphone and the WAV — is worded here too
//! ([`describe_recording`]).

use molf_proto::{CallError, ErrorCode, RefusedReason, VoiceFailure};

use crate::gui::voice::recorder::Failure;
use crate::t;

pub fn describe(error: &CallError) -> String {
    describe_on(error, None)
}

/// [`describe`], naming `host` where the sentence is about its daemon
/// or says nothing of where: a toast tells where it happened (D217, D258).
/// `None` with one host, where "the daemon" says it all.
pub fn describe_on(error: &CallError, host: Option<&str>) -> String {
    match error.code {
        ErrorCode::NoSuchSession => t!("error-no-such-session"),
        ErrorCode::StaleIncarnation => t!("error-stale-incarnation"),
        ErrorCode::Stale => t!("error-stale"),
        ErrorCode::Missing => t!("error-missing"),
        ErrorCode::TooLarge => t!("error-too-large"),
        ErrorCode::Unsupported => match host {
            Some(host) => t!("error-unsupported-on", host = host),
            None => t!("error-unsupported"),
        },
        // An integration says why in its own terms (D400); one a caller
        // does not name is paste.dev.su, whose publishing ends here.
        ErrorCode::Failed if error.integration_failure().is_some() => {
            describe_integration(molf_proto::PASTEDEV, error.integration_failure().expect("checked"), host)
        }
        // `Transcribe` says why in its own terms (V6); the details in slots
        // are the service's words, quoted, not ours to translate.
        ErrorCode::Failed => match error.voice_failure() {
            Some(VoiceFailure::NoApiKey) => match host {
                Some(host) => t!("voice-no-api-key-on", host = host),
                None => t!("voice-no-api-key"),
            },
            Some(VoiceFailure::Disabled) => match host {
                Some(host) => t!("voice-disabled-on", host = host),
                None => t!("voice-disabled"),
            },
            Some(VoiceFailure::TooLong) => t!("voice-too-long"),
            Some(VoiceFailure::Transport { message }) => t!("voice-failed", detail = message.as_str()),
            Some(VoiceFailure::Refused { status, message }) => {
                // The status is a code, not a count: shown as it is.
                t!("voice-refused", status = status.to_string(), detail = message.as_str())
            }
            // The local recogniser (D386): what to install or name, and
            // where, with the host when there are several.
            Some(VoiceFailure::NoPython { command, message }) => match host {
                Some(host) => {
                    t!("voice-no-python-on", host = host, command = command.as_str(), detail = message.as_str())
                }
                None => t!("voice-no-python", command = command.as_str(), detail = message.as_str()),
            },
            Some(VoiceFailure::NoWhisper { command, message }) => match host {
                Some(host) => {
                    t!("voice-no-whisper-on", host = host, command = command.as_str(), detail = message.as_str())
                }
                None => t!("voice-no-whisper", command = command.as_str(), detail = message.as_str()),
            },
            Some(VoiceFailure::NoModel { model, message }) => {
                t!("voice-no-model", model = model.as_str(), detail = message.as_str())
            }
            Some(VoiceFailure::Recogniser { message }) => t!("voice-recogniser-failed", detail = message.as_str()),
            None => match host {
                Some(host) => t!("error-failed-on", host = host),
                None => t!("error-failed"),
            },
        },
        ErrorCode::Refused => match error.reason() {
            Some(RefusedReason::Busy) => t!("error-refused-busy"),
            Some(RefusedReason::QueueFull) => t!("error-refused-queue-full"),
            Some(RefusedReason::SessionRunning) => t!("error-refused-session-running"),
            Some(RefusedReason::ProgramRunning) => t!("error-refused-program-running"),
            Some(RefusedReason::ShuttingDown) => match host {
                Some(host) => t!("error-refused-shutting-down-on", host = host),
                None => t!("error-refused-shutting-down"),
            },
            Some(RefusedReason::Observer) => t!("error-refused-observer"),
            Some(RefusedReason::LocalOnly) => t!("error-refused-local-only"),
            Some(RefusedReason::NetDisabled) => t!("error-refused-net-disabled"),
            Some(RefusedReason::PairingClosed) => t!("error-refused-pairing-closed"),
            Some(RefusedReason::NoSuchDevice) => t!("error-refused-no-such-device"),
            Some(RefusedReason::NoAddress) => t!("error-refused-no-address"),
            Some(RefusedReason::Ended) => t!("error-refused-ended"),
            Some(RefusedReason::AgentAsking) => t!("error-refused-agent-asking"),
            _ => t!("error-refused"),
        },
        // Whether it happened is not known. Said as such: not as a success,
        // and not as something to try again.
        ErrorCode::Unknown => t!("error-unknown"),
    }
}

/// [`describe_on`] of a call about the integration `id`: a failure of the
/// integration's said in its service's name (D459).
pub fn describe_for(id: &str, error: &CallError, host: Option<&str>) -> String {
    match error.integration_failure() {
        Some(failure) => describe_integration(id, failure, host),
        None => describe_on(error, host),
    }
}

/// Why a call about the integration `id` did nothing (D400). The service's
/// and the transport's words go into slots quoted; a status is a code,
/// shown as it is. A sentence that names the service is whole for each one
/// (D459); any id but OpenRouter's is paste.dev.su's.
pub fn describe_integration(id: &str, failure: &molf_proto::IntegrationFailure, host: Option<&str>) -> String {
    use molf_proto::IntegrationFailure as F;
    let openrouter = id == molf_proto::OPENROUTER;
    match failure {
        F::UnknownIntegration => t!("integration-unknown"),
        F::NotConnected if openrouter => match host {
            Some(host) => t!("integration-openrouter-not-connected-on", host = host),
            None => t!("integration-openrouter-not-connected"),
        },
        F::NotConnected => match host {
            Some(host) => t!("integration-not-connected-on", host = host),
            None => t!("integration-not-connected"),
        },
        F::BadToken => t!("integration-bad-token"),
        F::BadBaseUrl => t!("integration-bad-base-url"),
        F::Empty => t!("integration-empty"),
        F::TooLarge { limit } => t!("integration-too-large", limit = limit.to_string()),
        F::Refused { status: 401, .. } if openrouter => t!("integration-openrouter-unauthorized"),
        F::Refused { status: 401, .. } => t!("integration-unauthorized"),
        F::Refused { status: 403, .. } if openrouter => t!("integration-openrouter-forbidden"),
        F::Refused { status: 403, .. } => t!("integration-forbidden"),
        F::Refused { status: 429, .. } if openrouter => t!("integration-openrouter-rate-limited"),
        F::Refused { status: 429, .. } => t!("integration-rate-limited"),
        F::Refused { status, message: Some(message), .. } if openrouter => {
            t!("integration-openrouter-refused", status = status.to_string(), detail = message.as_str())
        }
        F::Refused { status, message: Some(message), .. } => {
            t!("integration-refused", status = status.to_string(), detail = message.as_str())
        }
        F::Refused { status, message: None, .. } if openrouter => {
            t!("integration-openrouter-refused-bare", status = status.to_string())
        }
        F::Refused { status, message: None, .. } => t!("integration-refused-bare", status = status.to_string()),
        F::Unreachable { detail } if openrouter => t!("integration-openrouter-unreachable", detail = detail.as_str()),
        F::Unreachable { detail } => t!("integration-unreachable", detail = detail.as_str()),
        F::Unreadable { detail } => t!("integration-unreadable", detail = detail.as_str()),
    }
}

/// Why the server on `port` was not stopped (D432), naming `host` when the
/// window has several (D258, D435). What the system said goes into a
/// slot, quoted.
pub fn describe_port(failure: &molf_proto::PortFailure, port: u16, host: Option<&str>) -> String {
    use molf_proto::PortFailure as F;
    let port = port.to_string();
    let port = port.as_str();
    match (failure, host) {
        (F::NotListening, None) => t!("port-stop-not-listening", port = port),
        (F::NotListening, Some(host)) => t!("port-stop-not-listening-on", port = port, host = host),
        (F::OwnProcess, None) => t!("port-stop-own", port = port),
        (F::OwnProcess, Some(host)) => t!("port-stop-own-on", port = port, host = host),
        (F::Signal { message }, None) => t!("port-stop-refused", port = port, detail = message.as_str()),
        (F::Signal { message }, Some(host)) => {
            t!("port-stop-refused-on", port = port, host = host, detail = message.as_str())
        }
        (F::Survived, None) => t!("port-stop-survived", port = port),
        (F::Survived, Some(host)) => t!("port-stop-survived-on", port = port, host = host),
    }
}

/// What to say for the window's half of a dictation — the microphone and
/// the WAV. The detail in a slot is the audio stack's or the system's: not
/// ours to translate. A thread of ours that died gets a sentence of its own
/// rather than an English fragment in that slot. The service's failures
/// come back from the daemon as a `CallError` and are worded in
/// [`describe_on`].
pub fn describe_recording(failure: &Failure) -> String {
    use molf_voice::Error;
    let error = match failure {
        Failure::Audio(error) => error,
        Failure::NoThread(detail) => return t!("voice-no-thread", detail = detail.as_str()),
        Failure::OpenBroke => return t!("voice-open-broke"),
        Failure::StopBroke => return t!("voice-stop-broke"),
    };
    match error {
        Error::NoMicrophone => t!("voice-no-microphone"),
        Error::MicrophoneOpen(detail) => t!("voice-microphone-failed", detail = detail.as_str()),
        Error::MicrophoneLost(detail) => t!("voice-microphone-lost", detail = detail.as_str()),
        // macOS asks per app, and a refusal sounds like a muted microphone.
        Error::Silence if cfg!(target_os = "macos") => t!("voice-silence-macos"),
        Error::Silence => t!("voice-silence"),
        Error::TooLong => t!("voice-too-long"),
        Error::Transport(detail) | Error::Convert(detail) => t!("voice-failed", detail = detail.as_str()),
        // The daemon's half, which the window never produces.
        Error::NoApiKey
        | Error::Service { .. }
        | Error::NoPython { .. }
        | Error::NoWhisper { .. }
        | Error::NoModel { .. }
        | Error::Recogniser(_) => t!("error-failed"),
    }
}
