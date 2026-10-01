//! What is wrong with the configuration, in the person's language (C3).
//!
//! Every kind of problem is its own whole message; the facts go into its
//! slots, never a ready-made phrase (L5). The only untranslated text is a
//! `detail` quoted from a parser or from the system.

use molf_proto::DaemonProblem;
use molf_settings::{
    ApplyError, Problem, ProblemKind,
    problem::{ArgumentError, ContextError, KeystrokeError},
};

use crate::t;

/// Where: `settings.json:3:5`, or the file alone.
pub fn place(problem: &Problem) -> String {
    let file = problem.file;
    match problem.place {
        Some(place) => t!("config-problem-place", file = file, line = place.line, column = place.column),
        None => t!("config-problem-file", file = file),
    }
}

/// What, as a sentence.
pub fn message(kind: &ProblemKind) -> String {
    match kind {
        ProblemKind::Read { detail } => t!("config-read", detail = detail.as_str()),
        ProblemKind::Syntax { detail } => t!("config-syntax", detail = detail.as_str()),
        ProblemKind::NotAnObject => t!("config-not-an-object"),
        ProblemKind::UnknownKey { key, near: None } => t!("config-unknown-key", key = key.as_str()),
        ProblemKind::UnknownKey { key, near: Some(near) } => {
            t!("config-unknown-key-near", key = key.as_str(), near = near.as_str())
        }
        ProblemKind::BadValue { key, detail } => t!("config-bad-value", key = key.as_str(), detail = detail.as_str()),
        ProblemKind::Unrepairable => t!("config-unrepairable"),
        ProblemKind::UnknownKeymapField { field } => t!("keymap-unknown-field", field = field.as_str()),
        ProblemKind::SectionsNotAnArray => t!("keymap-sections-not-an-array"),
        ProblemKind::SectionNotAnObject => t!("keymap-section-not-an-object"),
        ProblemKind::UnknownSectionField { field } => t!("keymap-unknown-section-field", field = field.as_str()),
        ProblemKind::ContextNotAString => t!("keymap-context-not-a-string"),
        ProblemKind::RowsNotAnObject => t!("keymap-rows-not-an-object"),
        ProblemKind::BadBinding => t!("keymap-bad-binding"),
        ProblemKind::BadContext { error } => match error {
            ContextError::Unexpected { character } => {
                t!("keymap-context-unexpected", character = character.to_string())
            }
            ContextError::Truncated => t!("keymap-context-truncated"),
            ContextError::Unclosed => t!("keymap-context-unclosed"),
        },
        ProblemKind::UnknownContext { name, near } => {
            t!("keymap-unknown-context", name = name.as_str(), near = near.as_str())
        }
        ProblemKind::UnknownCommand { name, near: None } => t!("keymap-unknown-command", name = name.as_str()),
        ProblemKind::UnknownCommand { name, near: Some(near) } => {
            t!("keymap-unknown-command-near", name = name.as_str(), near = near.as_str())
        }
        ProblemKind::BadArgument { command, error } => argument(command, error),
        ProblemKind::BadKeystroke { written, error } => {
            let written = written.as_str();
            match error {
                KeystrokeError::Empty => t!("keymap-keystroke-empty"),
                KeystrokeError::NotAModifier { modifier } => {
                    t!("keymap-keystroke-not-a-modifier", written = written, modifier = modifier.as_str())
                }
                KeystrokeError::NoKey => t!("keymap-keystroke-no-key", written = written),
                KeystrokeError::NotAKey { key } => {
                    t!("keymap-keystroke-not-a-key", written = written, key = key.as_str())
                }
            }
        }
        ProblemKind::BoundTwice { keystrokes, winner, loser } => {
            t!("keymap-bound-twice", keystrokes = keystrokes.as_str(), winner = winner.as_str(), loser = loser.as_str())
        }
        ProblemKind::Refused { detail } => t!("keymap-refused", detail = detail.as_str()),
    }
}

/// A whole sentence per cause and per "the argument" or "a field of it":
/// the two are phrased differently, not one sentence with a word swapped.
fn argument(command: &str, error: &ArgumentError) -> String {
    match error {
        ArgumentError::Unexpected => t!("keymap-argument-unexpected", command = command),
        ArgumentError::Missing { example } => {
            t!("keymap-argument-missing", command = command, example = example.as_str())
        }
        ArgumentError::NotAnObject { example } => {
            t!("keymap-argument-not-an-object", command = command, example = example.as_str())
        }
        ArgumentError::MissingField { field } => {
            t!("keymap-argument-missing-field", command = command, field = field.as_str())
        }
        ArgumentError::UnknownField { field } => {
            t!("keymap-argument-unknown-field", command = command, field = field.as_str())
        }
        ArgumentError::NotANumber { field: None } => t!("keymap-argument-not-a-number", command = command),
        ArgumentError::NotANumber { field: Some(field) } => {
            t!("keymap-field-not-a-number", command = command, field = field.as_str())
        }
        ArgumentError::NotAString { field: None } => t!("keymap-argument-not-a-string", command = command),
        ArgumentError::NotAString { field: Some(field) } => {
            t!("keymap-field-not-a-string", command = command, field = field.as_str())
        }
        ArgumentError::NotAChoice { field: None, choices } => {
            t!("keymap-argument-not-a-choice", command = command, choices = choices.as_str())
        }
        ArgumentError::NotAChoice { field: Some(field), choices } => {
            t!("keymap-field-not-a-choice", command = command, field = field.as_str(), choices = choices.as_str())
        }
    }
}

/// The file a problem of the daemon's is about, as the place column shows
/// it.
pub fn daemon_place(problem: &DaemonProblem) -> String {
    match problem {
        DaemonProblem::StateSetAside { kept_as: path, .. }
        | DaemonProblem::StateUnreadable { path, .. }
        | DaemonProblem::StateNotWritten { path, .. }
        | DaemonProblem::RemoteIdentity { path, .. }
        | DaemonProblem::RolledBack { path, .. } => path.display(),
        DaemonProblem::RemoteListen { listen, .. } => listen.clone(),
    }
}

/// What is wrong with the daemon's state file (ST8), a whole sentence per
/// kind; `detail` is the system's own words, verbatim.
pub fn daemon_message(problem: &DaemonProblem) -> String {
    match problem {
        DaemonProblem::StateSetAside { detail, .. } => t!("daemon-state-set-aside", detail = detail.as_str()),
        DaemonProblem::StateUnreadable { detail, .. } => t!("daemon-state-unreadable", detail = detail.as_str()),
        DaemonProblem::StateNotWritten { detail, .. } => t!("daemon-state-not-written", detail = detail.as_str()),
        DaemonProblem::RemoteListen { detail, .. } => t!("daemon-remote-listen", detail = detail.as_str()),
        DaemonProblem::RemoteIdentity { detail, .. } => t!("daemon-remote-identity", detail = detail.as_str()),
        DaemonProblem::RolledBack { detail, .. } => t!("daemon-rolled-back", detail = detail.as_str()),
    }
}

/// Why the menu's change did not reach `settings.json` (S10: never shown as
/// saved).
pub fn not_saved(error: &ApplyError) -> String {
    match error {
        ApplyError::Conflict(_) => t!("settings-not-saved-conflict"),
        ApplyError::Broken(_) => t!("settings-not-saved-broken"),
        ApplyError::NotAnObject { key } => t!("settings-not-saved-not-an-object", key = key.as_str()),
        ApplyError::Io(error) => t!("settings-not-saved-io", detail = error.to_string()),
    }
}
