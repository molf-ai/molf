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

/// Whether a problem is D157's error — the file is not applied as a whole,
/// or what should be kept may be lost — rather than a warning: one entry
/// passed over while the rest works.
pub fn is_error(kind: &ProblemKind) -> bool {
    matches!(
        kind,
        ProblemKind::Read { .. } | ProblemKind::Syntax { .. } | ProblemKind::NotAnObject | ProblemKind::Unrepairable
    )
}

/// The same for the daemon's: without its key no phone is let in; an entry
/// of `net.listen` passed over, or sessions left for a newer daemon, leave
/// the rest working.
pub fn daemon_is_error(problem: &DaemonProblem) -> bool {
    matches!(problem, DaemonProblem::NetIdentity { .. })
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
        ProblemKind::Renamed { key, now } => t!("config-renamed", key = key.as_str(), now = now.as_str()),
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
        DaemonProblem::NetIdentity { path, .. } => path.display(),
        DaemonProblem::NetListen { listen, .. } => listen.clone(),
        DaemonProblem::NewerSessions { .. } => t!("daemon-newer-sessions-place"),
    }
}

/// What is wrong on the daemon's side, a whole sentence per kind; `detail`
/// is the system's own words, verbatim.
pub fn daemon_message(problem: &DaemonProblem) -> String {
    match problem {
        DaemonProblem::NetListen { detail, .. } => t!("daemon-net-listen", detail = detail.as_str()),
        DaemonProblem::NetIdentity { detail, .. } => t!("daemon-net-identity", detail = detail.as_str()),
        &DaemonProblem::NewerSessions { count } => t!("daemon-newer-sessions", count = count),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// D157: a file not applied is red; a key passed over is a warning.
    #[test]
    fn a_file_not_applied_is_an_error_and_a_key_passed_over_a_warning() {
        assert!(is_error(&ProblemKind::Syntax { detail: String::new() }));
        assert!(!is_error(&ProblemKind::UnknownKey { key: "x".into(), near: None }));
        assert!(!is_error(&ProblemKind::BadBinding));
        assert!(daemon_is_error(&DaemonProblem::NetIdentity {
            path: molf_proto::WirePath::new("/k"),
            detail: String::new()
        }));
        assert!(!daemon_is_error(&DaemonProblem::NewerSessions { count: 1 }));
    }

    /// D250: an old section names its new name, whole, in the window's
    /// words.
    #[test]
    fn a_renamed_section_says_its_new_name() {
        let said = message(&ProblemKind::Renamed { key: "remote".into(), now: "net".into() });
        assert!(said.contains("remote") && said.contains("net"), "{said}");
    }
}
