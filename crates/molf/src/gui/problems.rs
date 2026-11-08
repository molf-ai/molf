//! What is so with the configuration and with every daemon, in the
//! person's language (C3, D157, D330, D342).
//!
//! The window's own files' problems become Activity entries here — the
//! window is their source, so their kind is said here — and every daemon
//! condition is worded here, for every place that draws its entry: the
//! Activity list, the line under its setting, a toast. A new kind of
//! condition is a branch here and a message in the catalogue; no place has
//! to learn it.
//!
//! What a button may do is the core's to bound (`molf_core::activity`): a
//! daemon's condition carries only its own remedies, carried out on its own
//! host, so no daemon — least of all one of another machine — can make
//! this window write its own `settings.json` or run a command of its
//! choosing.
//!
//! Every kind of problem is its own whole message; the facts go into its
//! slots, never a ready-made phrase (L5). The only untranslated text is a
//! `detail` quoted from a parser or from the system.

pub use molf_core::activity::{About, ConfigFile};
use molf_core::activity::{Act, Kind, Scope, What};
use molf_proto::{ConditionKind, ConfigProblem, FilePlace};
use molf_settings::{
    ApplyError, Problem, ProblemKind,
    problem::{ArgumentError, ContextError, KeystrokeError},
};

use crate::gui::activity::{Entry, Source};
use crate::t;

/// The command whose name and whose `Need::Here` the unlock button has.
const UNLOCK: &str = "daemon::UnlockKeyring";

/// The label of the unlock button: the command's own name.
pub fn unlock_label() -> String {
    molf_keymap::command(UNLOCK)
        .and_then(|spec| spec.invocations().into_iter().next().map(|invocation| invocation.label))
        .map(crate::i18n::label)
        .unwrap_or_else(|| UNLOCK.to_string())
}

/// The problems of the window's own `settings.json` and `keymap.json` as
/// entries: what only the person can settle — red is for a try that
/// failed, and a file that does not apply is no try (D342) — with Open file,
/// the one button (D330).
pub fn config_entries(problems: &[Problem]) -> Vec<Entry> {
    problems.iter().map(window_problem).collect()
}

fn window_problem(problem: &Problem) -> Entry {
    use molf_settings::Document as _;
    // A built-in layer is nothing of the person's to open.
    let file = if problem.file == molf_settings::GuiSettings::FILE_NAME {
        Some(ConfigFile::Settings)
    } else if problem.file == molf_keymap::USER_FILE {
        Some(ConfigFile::Keymap)
    } else {
        None
    };
    let key = match &problem.kind {
        ProblemKind::UnknownKey { key, .. } | ProblemKind::Renamed { key, .. } | ProblemKind::BadValue { key, .. } => {
            key.split('.').map(str::to_string).collect()
        }
        _ => Vec::new(),
    };
    let about = file.map(|file| About {
        file,
        key,
        place: problem.place.map(|place| FilePlace { line: place.line, column: place.column }),
    });
    let what = What::Words { title: None, text: message(&problem.kind), detail: Some(place(problem)) };
    // A built-in layer's is the keymap's: the only built-in files there are.
    let source = Source::Config(file.unwrap_or(ConfigFile::Keymap));
    Entry::new(source, Scope::App, Kind::Action, what)
        .with_about(about)
        .with_acts(file.map(Act::OpenFile).into_iter().collect())
}

/// A daemon's condition in words: where, what, and the system's own words
/// for "details".
pub fn condition_words(kind: &ConditionKind, about: Option<&About>) -> (String, String, Option<String>) {
    let (place, message, detail) = match kind {
        ConditionKind::NetListen { listen, detail } => (listen.clone(), t!("daemon-net-listen"), Some(detail.clone())),
        ConditionKind::NetIdentity { path, detail } => {
            (path.display(), t!("daemon-net-identity"), Some(detail.clone()))
        }
        &ConditionKind::NewerSessions { count } => {
            (t!("daemon-newer-sessions-place"), t!("daemon-newer-sessions", count = count), None)
        }
        ConditionKind::Config { problem } => {
            let place = match about.and_then(|about| about.place) {
                Some(place) => {
                    t!("config-problem-place", file = DAEMON_FILE, line = place.line, column = place.column)
                }
                None => t!("config-problem-file", file = DAEMON_FILE),
            };
            (place, message(&config_kind(problem)), None)
        }
        ConditionKind::HistoryNoKeyring => (t!("problem-place-history"), t!("condition-history-no-keyring"), None),
        ConditionKind::HistoryLostNoKeyring => {
            (t!("problem-place-history"), t!("condition-history-lost-no-keyring"), None)
        }
        ConditionKind::HistoryKeyringLocked => {
            (t!("problem-place-history"), t!("condition-history-keyring-locked"), None)
        }
        ConditionKind::HistoryKeyringFailed { detail } => {
            (t!("problem-place-history"), t!("condition-history-keyring-failed"), Some(detail.clone()))
        }
        ConditionKind::HistoryKeyringSilent => {
            (t!("problem-place-history"), t!("condition-history-keyring-silent"), None)
        }
        ConditionKind::HistoryKeyUnusable => (t!("problem-place-history"), t!("condition-history-key-unusable"), None),
        ConditionKind::HistoryNotWritten { detail } => {
            (t!("problem-place-history"), t!("condition-history-not-written"), Some(detail.clone()))
        }
    };
    (place, message, detail.filter(|detail| !detail.is_empty()))
}

const DAEMON_FILE: &str = "daemon.json";

/// The wire's kind as the configuration's own, so that one sentence per
/// kind serves `daemon.json` and the window's files alike.
fn config_kind(problem: &ConfigProblem) -> ProblemKind {
    match problem.clone() {
        ConfigProblem::Read { detail } => ProblemKind::Read { detail },
        ConfigProblem::Syntax { detail } => ProblemKind::Syntax { detail },
        ConfigProblem::NotAnObject => ProblemKind::NotAnObject,
        ConfigProblem::UnknownKey { key, near } => ProblemKind::UnknownKey { key, near },
        ConfigProblem::Renamed { key, now } => ProblemKind::Renamed { key, now },
        ConfigProblem::BadValue { key, detail } => ProblemKind::BadValue { key, detail },
        ConfigProblem::Unrepairable => ProblemKind::Unrepairable,
    }
}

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

    /// D342: a file not applied and a key passed over are both for the
    /// person to settle — red is only a try that failed.
    #[test]
    fn a_files_problem_is_for_the_person_with_open_file() {
        let problem = |kind| Problem { file: "settings.json", place: None, kind };
        assert_eq!(window_problem(&problem(ProblemKind::Syntax { detail: String::new() })).kind, Kind::Action);
        let unknown = window_problem(&problem(ProblemKind::UnknownKey { key: "terminal.x".into(), near: None }));
        assert_eq!(unknown.about.map(|about| about.key), Some(vec!["terminal".to_string(), "x".to_string()]));
        assert_eq!(unknown.acts, [Act::OpenFile(ConfigFile::Settings)]);
        let built_in = Problem { file: "default-linux.json", place: None, kind: ProblemKind::BadBinding };
        assert_eq!(window_problem(&built_in).acts, [], "nothing of the person's to open");
    }

    /// The system's words go to "details", not into the sentence.
    #[test]
    fn a_ports_reason_is_its_detail() {
        let kind = ConditionKind::NetListen { listen: "wlan0:7600".into(), detail: "port taken".into() };
        let (place, message, detail) = condition_words(&kind, None);
        assert_eq!(place, "wlan0:7600");
        assert_eq!(detail.as_deref(), Some("port taken"));
        assert!(!message.contains("port taken"), "{message}");
    }

    /// D250: an old section names its new name, whole, in the window's
    /// words.
    #[test]
    fn a_renamed_section_says_its_new_name() {
        let said = message(&ProblemKind::Renamed { key: "remote".into(), now: "net".into() });
        assert!(said.contains("remote") && said.contains("net"), "{said}");
    }
}
