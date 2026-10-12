//! How a computer stands, in the window's words — once, for every place
//! that says it:
//! the settings sidebar and the computer's page, the foot of the session
//! list and its popover, the window's own bar, a disconnected terminal, the
//! "Disconnect a computer…" picker. Each state has one word everywhere; a
//! place chooses which parts to show, never its own wording.
//!
//! How bad it is, what to do and where it is said are the core's
//! (`molf_core::status`), the same as the phone's; the words are here.

use std::{path::Path, time::SystemTime};

use chrono::{Local, TimeZone as _};
pub use molf_core::status::{Action, Level};
use molf_core::{
    line::{Line, LinkState, Refusal},
    retry::QUICK_TRIES,
    status::Standing,
};
use molf_proto::{AgentState, SessionInfo};

use super::link::Failure;
use crate::t;

/// A failure in the window's words: molf's reason as a sentence of the
/// catalogue, `ssh`'s words as they came (D222). The reason itself is the
/// core's; only the wording is the window's.
pub trait Describe {
    fn describe(&self) -> String;
}

impl Describe for Failure {
    fn describe(&self) -> String {
        match self {
            Failure::Said(said) => said.clone(),
            Failure::NoSsh(detail) => t!("link-failed-no-ssh", detail = detail.as_str()),
            Failure::NoAnswer => t!("link-failed-no-answer"),
            Failure::Closed => t!("link-failed-closed"),
            Failure::ServerFailed(None) => t!("link-failed-server"),
            Failure::ServerFailed(Some(log)) => t!("link-failed-server-log", log = log.as_str()),
            Failure::Unexpected => t!("link-failed-unexpected"),
            Failure::OldStayed(detail) => t!("link-failed-old-stayed", detail = detail.as_str()),
            // The window reaches no computer by address, and is never
            // refused a handshake: the phone's reasons, worded as a line
            // that broke.
            Failure::Daemon(detail) | Failure::Unreachable(detail) | Failure::NotLetIn(detail) => {
                t!("link-failed-daemon", detail = detail.as_str())
            }
            Failure::Here(detail) => t!("link-failed-here", detail = detail.as_str()),
            Failure::Copy(detail) => t!("link-failed-copy", detail = detail.as_str()),
        }
    }
}

/// The label of an action, the same on every button that offers it.
pub fn label(action: Action) -> String {
    match action {
        Action::Retry => t!("computer-retry"),
        Action::Start => t!("computer-start"),
        Action::Restart => t!("computer-restart"),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub level: Level,
    /// A word or two: beside the computer in the sidebar and at the foot
    /// of the list.
    pub word: String,
    /// The word as the heading of the computer's page, with since when,
    /// where that is known (D219).
    pub head: String,
    /// A sentence that names the computer: the popover's title, the
    /// window's bar for this machine, a disconnected terminal.
    pub title: String,
    /// Sentences of molf's own about it.
    pub detail: Vec<String>,
    /// What the other side said, shown as it came — `ssh`'s last words —
    /// or the path a server goes to: data, not a sentence of ours.
    pub said: Option<String>,
    pub action: Option<Action>,
    /// How far the copy of the server has come, in percent (D212).
    pub progress: Option<u8>,
    /// This machine's line leaves the window nothing to show: its bar
    /// says why.
    pub bar: bool,
    /// The list's foot has a line for it (D211). A computer merely away
    /// whose rows are in the list has none: its rows say "offline".
    pub foot: bool,
}

/// What is known around the line: what the computer is called, its
/// sessions, where this machine's daemon logs.
pub struct Context<'a> {
    pub host: &'a str,
    pub sessions: &'a [SessionInfo],
    pub daemon_log: &'a Path,
}

pub fn of(line: &Line, facts: &Context) -> Status {
    let (here, host) = (line.policy().local, facts.host);
    let Standing { level, action, bar, foot } = molf_core::status::of(line, !facts.sessions.is_empty());
    let blank = |word: String, title: String| Status {
        level,
        head: word.clone(),
        word,
        title,
        detail: Vec::new(),
        said: None,
        action,
        progress: None,
        bar,
        foot,
    };
    // `ssh`'s words in their block; molf's own reason is a sentence.
    let split =
        |failure: &Failure| (failure.said().is_none().then(|| failure.describe()), failure.said().map(str::to_string));
    match line.state() {
        LinkState::Connected => {
            let word = if here { t!("computer-running") } else { t!("computer-connected") };
            let waiting = facts
                .sessions
                .iter()
                .filter(|s| s.agent.as_ref().is_some_and(|a| a.state == AgentState::Waiting))
                .count();
            let detail = vec![t!("computer-sessions", count = facts.sessions.len(), waiting = waiting)];
            Status { detail, ..blank(word.clone(), word) }
        }
        LinkState::Connecting => {
            let title = if here { t!("daemon-connecting") } else { t!("computer-connecting-to", host = host) };
            blank(t!("computer-connecting"), title)
        }
        // Out of sight is the phone's; the window says it as away.
        LinkState::Reconnecting | LinkState::Paused => {
            let title = if here { t!("daemon-reconnecting") } else { t!("computer-cant-reach-title", host = host) };
            let (ours, said) = line.last_said().map(split).unwrap_or_default();
            let tried = if line.tries() >= QUICK_TRIES {
                t!("computer-tried", count = line.tries())
            } else {
                t!("computer-offline-body")
            };
            let head = match line.away_since().and_then(clock) {
                Some(time) => t!("computer-cant-reach-since", time = time),
                None => t!("computer-cant-reach"),
            };
            Status {
                head,
                detail: ours.into_iter().chain([tried]).collect(),
                said,
                ..blank(t!("computer-cant-reach"), title)
            }
        }
        LinkState::Failed(failure) => {
            let title = if here {
                t!("daemon-failed", log = facts.daemon_log.display().to_string())
            } else {
                t!("computer-cant-reach-title", host = host)
            };
            let (ours, said) = split(failure);
            Status { detail: ours.into_iter().collect(), said, ..blank(t!("computer-not-running"), title) }
        }
        LinkState::SeatTaken => blank(t!("computer-not-running"), t!("daemon-seat-taken")),
        LinkState::NoSessionList(error) => {
            let reason = match error {
                Some(error) => crate::errors::describe(error),
                None => t!("error-unsupported"),
            };
            blank(t!("computer-not-running"), t!("daemon-no-session-list", reason = reason.as_str()))
        }
        LinkState::Stopped => blank(t!("computer-stopped"), t!("computer-stopped-title", host = host)),
        LinkState::Refused(Refusal::OtherBuild { sessions, .. }) => Status {
            detail: vec![restart_body(*sessions)],
            ..blank(t!("computer-version-mismatch"), t!("computer-restart-title", host = host))
        },
        // Only where it goes, not a command: what this machine has does
        // not run there (one that would was put there already, D212), and
        // the server for that system comes from wherever the person gets
        // molf.
        LinkState::Refused(Refusal::ServerMissing { platform, path, .. }) => {
            let os = molf_client::machine::system_name(platform);
            Status {
                detail: vec![t!("computer-needs-molf-body", os = os.as_str())],
                said: Some(path.clone()),
                ..blank(
                    t!("computer-needs-molf", os = os.as_str()),
                    t!("computer-needs-molf-title", host = host, os = os.as_str()),
                )
            }
        }
        LinkState::SignInFailed(failure) => {
            let (ours, said) = split(failure);
            Status {
                detail: ours.into_iter().collect(),
                said,
                ..blank(t!("computer-sign-in-failed"), t!("computer-sign-in-title", host = host))
            }
        }
        // Its own words: what keeps the server from getting there, and
        // Try again, which copies it again.
        LinkState::InstallFailed { failure, .. } => {
            let (ours, said) = split(failure);
            Status {
                detail: ours.into_iter().collect(),
                said,
                ..blank(t!("computer-install-failed"), t!("computer-install-failed-title", host = host))
            }
        }
        LinkState::Installing { done, missing } => {
            let path = match missing {
                Refusal::ServerMissing { path, .. } => Some(path.clone()),
                Refusal::OtherBuild { .. } => None,
            };
            Status {
                said: path,
                progress: Some(*done),
                ..blank(t!("computer-installing"), t!("computer-installing-title", host = host))
            }
        }
    }
}

/// What restarting a daemon of another build there costs, in sessions
/// counted by its processes (D223).
fn restart_body(sessions: Option<usize>) -> String {
    match sessions {
        Some(count) => t!("computer-restart-body", count = count),
        None => t!("computer-restart-body-unknown"),
    }
}

/// "14:02", in this computer's time zone.
fn clock(at: SystemTime) -> Option<String> {
    let secs = at.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    Local.timestamp_opt(secs as i64, 0).single().map(|at| at.format("%H:%M").to_string())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use molf_core::line::{Event, Policy, window};

    use super::*;
    use crate::gui::computer::origin::Origin;

    fn facts() -> Context<'static> {
        Context { host: "devbox", sessions: &[], daemon_log: Path::new("/s/daemon.log") }
    }

    fn line(origin: Origin) -> window::Line {
        let mut line = window::Line::new(origin.policy(None), false);
        line.apply(Event::Start);
        line
    }

    fn lost(origin: Origin) -> window::Line {
        let mut line = line(origin);
        line.apply(Event::Reached(1));
        line.apply(Event::Closed { attempt: 1, intended: false, at: SystemTime::now() });
        line
    }

    /// A computer away says one word wherever it is shown, and only another
    /// computer with no rows has a line at the foot.
    #[test]
    fn a_state_has_one_word() {
        let status = of(&lost(Origin::Ssh { host: "devbox".into() }), &facts());
        assert_eq!(status.word, t!("computer-cant-reach"));
        assert_eq!(status.level, Level::Attention);
        assert_eq!(status.action, Some(Action::Retry));
        assert!(status.foot && !status.bar);
        assert_ne!(status.head, status.word, "the page says since when");

        let status = of(&lost(Origin::Here), &facts());
        assert_eq!(status.word, t!("computer-cant-reach"));
        assert!(status.bar && !status.foot, "this machine's bar says it");
    }

    /// `ssh`'s words are shown as they came; molf's own reason is a
    /// sentence of the catalogue.
    #[test]
    fn ssh_words_go_in_their_block() {
        let mut far = line(Origin::Ssh { host: "devbox".into() });
        let said = Failure::Said("devbox: Permission denied (publickey).".into());
        far.apply(Event::Failed(1, said, SystemTime::now()));
        let status = of(&far, &facts());
        assert_eq!(status.said.as_deref(), Some("devbox: Permission denied (publickey)."));
        assert!(status.detail.is_empty());
        let policy = Policy { quick: Duration::ZERO, ..Origin::Ssh { host: "x".into() }.policy(None) };
        let mut far = window::Line::new(policy, true);
        far.apply(Event::Start);
        far.apply(Event::Failed(1, Failure::NoAnswer, SystemTime::now()));
        let status = of(&far, &facts());
        assert_eq!((status.said, status.detail), (None, vec![Failure::NoAnswer.describe()]));
    }

    /// The restart of another build is the one action that replaces.
    #[test]
    fn another_build_asks_for_a_restart() {
        let mut here = line(Origin::Here);
        here.apply(window::Event::Refused(
            1,
            Refusal::OtherBuild { daemon: "a".into(), this: "b".into(), sessions: Some(2) },
        ));
        let status = of(&here, &facts());
        assert_eq!(status.word, t!("computer-version-mismatch"));
        assert!(status.action.is_some_and(Action::replaces));
        assert!(status.foot && !status.bar);
    }
}
