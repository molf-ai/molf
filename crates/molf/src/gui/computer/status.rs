//! How a computer stands, in words — once, for every place that says it:
//! the settings sidebar and the computer's page, the foot of the session
//! list and its popover, the window's own bar, a disconnected terminal, the
//! "Disconnect a computer…" picker. Each state has one word everywhere; a
//! place chooses which parts to show, never its own wording.
//!
//! The level is D157's: what notifications will be coloured and placed by
//! (docs/plan/notifications.md). Nothing reads it for that yet.

use std::{path::Path, time::SystemTime};

use chrono::{Local, TimeZone as _};
use molf_client::computers::QUICK_TRIES;
use molf_proto::{AgentState, SessionInfo};

use super::{
    line::LinkState,
    link::{Failure, Refusal},
    origin::Origin,
    reconnect::Reconnect,
};
use crate::t;

/// D157's four levels, by what the state means to the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// A fact; nothing to do.
    Info,
    /// All is well.
    Done,
    /// Something is wrong, and work goes on.
    Attention,
    /// What should be is not.
    Error,
}

/// The one thing to do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Try the line again now.
    Retry,
    /// Start a daemon stopped on purpose.
    Start,
    /// Stop a daemon of another build for this one (D204).
    Restart,
}

impl Action {
    pub fn label(self) -> String {
        match self {
            Action::Retry => t!("computer-retry"),
            Action::Start => t!("computer-start"),
            Action::Restart => t!("computer-restart"),
        }
    }

    /// Whether the try replaces a daemon of another build there.
    pub fn replaces(self) -> bool {
        self == Action::Restart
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

pub fn of(origin: &Origin, line: &Reconnect, facts: &Context) -> Status {
    let (here, host) = (origin.is_here(), facts.host);
    let blank = |level, word: String, title: String| Status {
        level,
        head: word.clone(),
        word,
        title,
        detail: Vec::new(),
        said: None,
        action: None,
        progress: None,
        bar: false,
        foot: false,
    };
    // `ssh`'s words in their block; molf's own reason is a sentence.
    let split =
        |failure: &Failure| (failure.said().is_none().then(|| failure.describe()), failure.said().map(str::to_string));
    let away = !here && facts.sessions.is_empty();
    match line.state() {
        LinkState::Connected => {
            let word = if here { t!("computer-running") } else { t!("computer-connected") };
            let waiting = facts
                .sessions
                .iter()
                .filter(|s| s.agent.as_ref().is_some_and(|a| a.state == AgentState::Waiting))
                .count();
            let detail = vec![t!("computer-sessions", count = facts.sessions.len(), waiting = waiting)];
            Status { detail, ..blank(Level::Done, word.clone(), word) }
        }
        LinkState::Connecting => {
            let title = if here { t!("daemon-connecting") } else { t!("computer-connecting-to", host = host) };
            Status { bar: here, foot: away, ..blank(Level::Info, t!("computer-connecting"), title) }
        }
        LinkState::Reconnecting => {
            let title = if here { t!("daemon-reconnecting") } else { t!("computer-cant-reach-title", host = host) };
            // This machine's daemon is back within a second, started anew
            // if it crashed (D157: the bar's reconnecting is a fact);
            // another computer away is something wrong while work goes on.
            let level = if here { Level::Info } else { Level::Attention };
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
                action: Some(Action::Retry),
                bar: here,
                foot: away,
                ..blank(level, t!("computer-cant-reach"), title)
            }
        }
        LinkState::Failed(failure) => {
            let title = if here {
                t!("daemon-failed", log = facts.daemon_log.display().to_string())
            } else {
                t!("computer-cant-reach-title", host = host)
            };
            let (ours, said) = split(failure);
            Status {
                detail: ours.into_iter().collect(),
                said,
                bar: here,
                ..blank(Level::Error, t!("computer-not-running"), title)
            }
        }
        LinkState::SeatTaken => {
            Status { bar: here, ..blank(Level::Error, t!("computer-not-running"), t!("daemon-seat-taken")) }
        }
        LinkState::NoSessionList(reason) => {
            let title = t!("daemon-no-session-list", reason = reason.as_str());
            Status { bar: here, ..blank(Level::Error, t!("computer-not-running"), title) }
        }
        LinkState::Stopped => Status {
            action: Some(Action::Start),
            foot: true,
            ..blank(Level::Info, t!("computer-stopped"), t!("computer-stopped-title", host = host))
        },
        LinkState::Refused(Refusal::OtherBuild { sessions, .. }) => Status {
            detail: vec![restart_body(*sessions)],
            action: Some(Action::Restart),
            foot: true,
            ..blank(Level::Attention, t!("computer-version-mismatch"), t!("computer-restart-title", host = host))
        },
        // Only where it goes, not a command: what this machine has does
        // not run there (one that would was put there already, D212), and
        // the server for that system comes from wherever the person gets
        // molf.
        LinkState::Refused(Refusal::ServerMissing { platform, path, .. }) => {
            let os = os_of(platform);
            Status {
                detail: vec![t!("computer-needs-molf-body", os = os.as_str())],
                said: Some(path.clone()),
                action: Some(Action::Retry),
                foot: true,
                ..blank(
                    Level::Attention,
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
                action: Some(Action::Retry),
                foot: true,
                ..blank(Level::Attention, t!("computer-sign-in-failed"), t!("computer-sign-in-title", host = host))
            }
        }
        // Its own words: what keeps the server from getting there, and
        // Try again, which copies it again.
        LinkState::InstallFailed { failure, .. } => {
            let (ours, said) = split(failure);
            Status {
                detail: ours.into_iter().collect(),
                said,
                action: Some(Action::Retry),
                foot: true,
                ..blank(
                    Level::Attention,
                    t!("computer-install-failed"),
                    t!("computer-install-failed-title", host = host),
                )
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
                foot: true,
                ..blank(Level::Info, t!("computer-installing"), t!("computer-installing-title", host = host))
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

/// The system in what `uname -sm` says, as people call it.
fn os_of(platform: &str) -> String {
    match platform.split_whitespace().next().unwrap_or_default() {
        "Darwin" => "macOS".to_string(),
        other => other.to_string(),
    }
}

/// "14:02", in this computer's time zone.
fn clock(at: SystemTime) -> Option<String> {
    let secs = at.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    Local.timestamp_opt(secs as i64, 0).single().map(|at| at.format("%H:%M").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::computer::origin::Seat;

    fn facts() -> Context<'static> {
        Context { host: "devbox", sessions: &[], daemon_log: Path::new("/s/daemon.log") }
    }

    fn at(state: LinkState) -> Reconnect {
        let mut line = Reconnect::default();
        line.set(state);
        line
    }

    /// A computer away says one word wherever it is shown, and only another
    /// computer with no rows has a line at the foot.
    #[test]
    fn a_state_has_one_word() {
        let far = Origin::ssh("devbox".into(), false);
        let mut line = Reconnect::default();
        line.closed(&far, false, SystemTime::now());
        let status = of(&far, &line, &facts());
        assert_eq!(status.word, t!("computer-cant-reach"));
        assert_eq!(status.level, Level::Attention);
        assert_eq!(status.action, Some(Action::Retry));
        assert!(status.foot && !status.bar);
        assert_ne!(status.head, status.word, "the page says since when");

        let here = Origin::Here(Seat::default());
        let status = of(&here, &line, &facts());
        assert_eq!(status.word, t!("computer-cant-reach"));
        assert!(status.bar && !status.foot, "this machine's bar says it");
    }

    /// `ssh`'s words are shown as they came; molf's own reason is a
    /// sentence of the catalogue.
    #[test]
    fn ssh_words_go_in_their_block() {
        let far = Origin::ssh("devbox".into(), false);
        let said = Failure::Said("devbox: Permission denied (publickey).".into());
        let status = of(&far, &at(LinkState::SignInFailed(said)), &facts());
        assert_eq!(status.said.as_deref(), Some("devbox: Permission denied (publickey)."));
        assert!(status.detail.is_empty());
        let status = of(&far, &at(LinkState::SignInFailed(Failure::NoAnswer)), &facts());
        assert_eq!((status.said, status.detail), (None, vec![Failure::NoAnswer.describe()]));
    }

    /// The restart of another build is the one action that replaces.
    #[test]
    fn another_build_asks_for_a_restart() {
        let refusal = Refusal::OtherBuild { daemon: "a".into(), this: "b".into(), sessions: Some(2) };
        let status = of(&Origin::Here(Seat::default()), &at(LinkState::Refused(refusal)), &facts());
        assert_eq!(status.word, t!("computer-version-mismatch"));
        assert!(status.action.is_some_and(Action::replaces));
        assert!(status.foot && !status.bar);
        assert_eq!(os_of("Darwin arm64"), "macOS");
    }
}
