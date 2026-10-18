//! What went wrong with a git call, in plain words (D302). The daemon says
//! why by kind; the words are the window's. What a program printed is
//! quoted in a slot, as it said it: git's and gh's messages are theirs to
//! word, not ours to translate.

use molf_proto::{CallError, GitFailure};

use crate::t;

/// `host` is the session's host by name: where a program is missing.
pub fn describe(error: &CallError, host: &str) -> String {
    let Some(failure) = error.git_failure() else {
        return crate::errors::describe_on(error, Some(host));
    };
    match failure {
        GitFailure::NoGit => t!("changes-error-no-git", host = host),
        GitFailure::NotARepository => t!("changes-error-not-a-repository"),
        GitFailure::NothingToCommit => t!("changes-error-nothing-to-commit"),
        GitFailure::EmptyMessage => t!("changes-error-empty-message"),
        GitFailure::Detached => t!("changes-error-detached"),
        GitFailure::NoRemote => t!("changes-error-no-remote"),
        GitFailure::NotPushed => t!("changes-error-not-pushed"),
        GitFailure::Rejected { message } => t!("changes-error-rejected", detail = message.as_str()),
        GitFailure::NoGh => t!("changes-error-no-gh", host = host),
        GitFailure::GhNotAuthenticated { .. } => t!("changes-error-gh-auth", host = host),
        GitFailure::NoClaude => t!("changes-error-no-claude", host = host),
        GitFailure::BadPath => t!("changes-error-bad-path"),
        // A limit in seconds is a quantity: the catalogue picks the form.
        GitFailure::TimedOut { seconds } => {
            let seconds = *seconds;
            t!("changes-error-timed-out", seconds = seconds)
        }
        GitFailure::Command { program, message, .. } if message.is_empty() => {
            t!("changes-error-command-silent", program = program.as_str())
        }
        GitFailure::Command { program, message, .. } => {
            t!("changes-error-command", program = program.as_str(), detail = message.as_str())
        }
    }
}
