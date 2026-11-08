//! How a host stands, in the window's words — once, for every place that
//! says it: its Activity entry (the button, the list, the window's empty
//! area), the settings sidebar and the host's page, the "Disconnect a
//! host…" picker. A row says only the word — Connected, Not connected,
//! Action needed (D254, D260); where the person looks closer the reason is
//! one sentence, with `ssh`'s words as they came, and one action. A place
//! chooses which parts to show, never its own wording.
//!
//! What the person has to do and what they can do are the core's
//! (`molf_core::status`), the same as the phone's; the words are here.

use std::{path::Path, time::SystemTime};

use chrono::{Local, TimeZone as _};
use molf_core::link::{Link, LinkState, Refusal};
pub use molf_core::status::{Action, Kind};
use molf_proto::SessionInfo;

use super::driver::Failure;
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
            // The window reaches no host by address, and is never
            // refused a handshake: the phone's reasons, worded as a link
            // that broke.
            Failure::Daemon(detail) | Failure::Unreachable(detail) | Failure::NotLetIn(detail) => {
                t!("link-failed-daemon", detail = detail.as_str())
            }
            Failure::Here(detail) => t!("link-failed-here", detail = detail.as_str()),
            Failure::HereNotStarted { detail: Some(detail), log } => {
                t!("link-failed-here-not-started", detail = detail.as_str(), log = log.as_str())
            }
            Failure::HereNotStarted { detail: None, log } => t!("link-failed-here-left", log = log.as_str()),
            Failure::Copy(detail) => t!("link-failed-copy", detail = detail.as_str()),
        }
    }
}

/// The label of an action, the same on every button that offers it.
pub fn label(action: Action) -> String {
    match action {
        Action::Retry => t!("host-retry"),
        Action::Start => t!("host-start"),
        Action::Bring => t!("host-other-build-restart"),
        Action::Reopen => t!("window-reopen"),
        // Pairing anew is the phone's; the window is never refused a
        // handshake, and offers it nowhere.
        Action::Pair => t!("host-retry"),
    }
}

/// The standing in a word: wait, or act (D254).
fn word(need: Option<Kind>) -> String {
    match need {
        None => t!("host-connected"),
        Some(Kind::Note | Kind::Progress) => t!("host-not-connected"),
        Some(Kind::Action | Kind::Failure) => t!("host-action-needed"),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    /// What the person has to do — the kind of its Activity entry; `None`
    /// while connected.
    pub need: Option<Kind>,
    /// The standing in a word: beside the host in the sidebar, in
    /// "Disconnect a host…".
    pub word: String,
    /// The few words the Activity button says for it when it is alone
    /// there: "rednite offline".
    pub short: String,
    /// The word as the heading of the host's page, with since when,
    /// where that is known (D219).
    pub head: String,
    /// The reason, as a sentence that names the host: the popover's
    /// title, the window's bar for this machine, a disconnected terminal,
    /// the line under the page's heading. Connected has no reason: the
    /// word itself.
    pub title: String,
    /// One sentence of molf's own more, where there is one: why the try
    /// failed, what to do by hand, what a restart closes.
    pub detail: Option<String>,
    /// What the other side said, shown as it came — `ssh`'s last words —
    /// or the path a server goes to: data, not a sentence of ours.
    pub said: Option<String>,
    pub action: Option<Action>,
}

impl Status {
    /// Whether only the person can settle it (D260).
    pub fn warns(&self) -> bool {
        matches!(self.need, Some(Kind::Action | Kind::Failure))
    }

    pub fn connected(&self) -> bool {
        self.need.is_none()
    }
}

/// What is known around the link: what the host is called, its
/// sessions, where this machine's daemon logs.
pub struct Context<'a> {
    pub name: &'a str,
    /// Other hosts are in the window too: a sentence about this one's
    /// daemon says which (D258). With one, "the daemon" says it all.
    pub several: bool,
    pub sessions: &'a [SessionInfo],
    pub daemon_log: &'a Path,
    /// This machine's daemon, still starting, waits for the person at the
    /// keyring's password window (DM12b).
    pub keyring_wait: bool,
}

pub fn of(link: &Link, facts: &Context) -> Status {
    let (here, name) = (link.policy().local, facts.name);
    let standing = molf_core::status::of(link);
    let (need, action) = (standing.need, standing.action);
    let word = word(need);
    let short = short(standing.reason, here, name);
    let blank = |title: String| Status {
        need,
        head: word.clone(),
        word: word.clone(),
        short: short.clone(),
        title,
        detail: None,
        said: None,
        action,
    };
    // `ssh`'s words in their block; molf's own reason is a sentence.
    let split =
        |failure: &Failure| (failure.said().is_none().then(|| failure.describe()), failure.said().map(str::to_string));
    // A restart's first seconds read as connected, as the core says.
    let state = if link.in_grace() { &LinkState::Connected } else { link.state() };
    match state {
        LinkState::Connected => {
            let waiting = facts
                .sessions
                .iter()
                .filter(|s| molf_core::attention::mark(s) == Some(molf_core::attention::Mark::Waiting))
                .count();
            let detail = Some(t!("host-sessions", count = facts.sessions.len(), waiting = waiting));
            Status { detail, ..blank(word.clone()) }
        }
        LinkState::Connecting if here && facts.keyring_wait => Status {
            detail: Some(t!("daemon-keyring-wait-detail")),
            ..blank(if facts.several { t!("daemon-keyring-wait-on", host = name) } else { t!("daemon-keyring-wait") })
        },
        LinkState::Connecting => blank(match (here, facts.several) {
            (true, false) => t!("daemon-connecting"),
            (true, true) => t!("daemon-connecting-on", host = name),
            (false, _) => t!("host-connecting-to", host = name),
        }),
        // Out of sight is the phone's; the window says it as away. How
        // many tries there were is not said (D254): Try again is the same
        // after one or after ten.
        LinkState::Reconnecting | LinkState::Paused => {
            let title = match (here, facts.several) {
                (true, false) => t!("daemon-reconnecting"),
                (true, true) => t!("daemon-reconnecting-on", host = name),
                (false, _) => t!("host-cant-reach-title", host = name),
            };
            let (detail, said) = link.last_said().map(split).unwrap_or_default();
            let head = match link.away_since().and_then(clock) {
                Some(time) => t!("host-not-connected-since", time = time),
                None => word.clone(),
            };
            Status { head, detail, said, ..blank(title) }
        }
        LinkState::Failed(failure) => {
            let log = facts.daemon_log.display().to_string();
            let title = match (here, facts.several) {
                (true, false) => t!("daemon-failed", log = log),
                (true, true) => t!("daemon-failed-on", host = name, log = log),
                (false, _) => t!("host-cant-reach-title", host = name),
            };
            let (detail, said) = split(failure);
            Status { detail, said, ..blank(title) }
        }
        LinkState::SeatTaken if facts.several => blank(t!("daemon-seat-taken-on", host = name)),
        LinkState::SeatTaken => blank(t!("daemon-seat-taken")),
        LinkState::NoSessionList(error) => {
            let reason = match error {
                Some(error) => crate::errors::describe(error),
                None => t!("error-unsupported"),
            };
            blank(if facts.several {
                t!("daemon-no-session-list-on", host = name, reason = reason.as_str())
            } else {
                t!("daemon-no-session-list", reason = reason.as_str())
            })
        }
        LinkState::Stopped => blank(t!("host-stopped-title", host = name)),
        LinkState::Refused(Refusal::OtherBuild { .. }) if here => blank(t!("window-other-build")),
        LinkState::Refused(Refusal::OtherBuild { .. }) => blank(t!("host-other-build", host = name)),
        // Only where it goes, not a command: what this machine has does
        // not run there (one that would was put there already, D212), and
        // the server for that system comes from wherever the person gets
        // molf.
        LinkState::Refused(Refusal::ServerMissing { platform, path, .. }) => {
            let os = molf_client::machine::system_name(platform);
            Status {
                detail: Some(t!("host-needs-molf-body", os = os.as_str())),
                said: Some(path.clone()),
                ..blank(t!("host-needs-molf-title", host = name, os = os.as_str()))
            }
        }
        LinkState::SignInFailed(failure) => {
            let (detail, said) = split(failure);
            Status { detail, said, ..blank(t!("host-sign-in-title", host = name)) }
        }
        // Its own words: what keeps the server from getting there, and
        // Try again, which copies it again.
        LinkState::InstallFailed { failure, .. } => {
            let (detail, said) = split(failure);
            Status { detail, said, ..blank(t!("host-install-failed-title", host = name)) }
        }
        LinkState::Installing { missing, .. } => {
            let path = match missing {
                Refusal::ServerMissing { path, .. } => Some(path.clone()),
                Refusal::OtherBuild { .. } => None,
            };
            Status { said: path, ..blank(t!("host-installing-title", host = name)) }
        }
    }
}

/// What the Activity button says for a host standing alone there: a few
/// words, the reason's sentence being for the list.
fn short(reason: molf_core::status::Reason, here: bool, name: &str) -> String {
    use molf_core::status::Reason::*;
    match reason {
        Connected => t!("host-connected"),
        Connecting if here => t!("activity-connecting"),
        Connecting => t!("activity-host-connecting", host = name),
        Retrying | Away | Paused if here => t!("activity-reconnecting"),
        Retrying | Away | Paused => t!("activity-host-offline", host = name),
        Stopped => t!("activity-host-stopped", host = name),
        Installing => t!("activity-host-installing", host = name),
        InstallFailed => t!("activity-host-install-failed", host = name),
        Failed | SeatTaken | NoSessionList if here => t!("activity-here-failed"),
        Failed | SeatTaken | NoSessionList => t!("activity-host-offline", host = name),
        OtherBuildHere => t!("activity-here-other-build"),
        OtherBuildKept => t!("activity-host-other-build", host = name),
        ServerMissing => t!("activity-host-needs-molf", host = name),
        SignInFailed | NotLetIn => t!("activity-host-sign-in", host = name),
    }
}

/// "14:02", in this host's time zone.
fn clock(at: SystemTime) -> Option<String> {
    let secs = at.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    Local.timestamp_opt(secs as i64, 0).single().map(|at| at.format("%H:%M").to_string())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use molf_core::link::{Event, Policy, window};

    use super::*;
    use crate::gui::host::reach::Reach;

    fn facts() -> Context<'static> {
        Context {
            name: "devbox",
            several: true,
            sessions: &[],
            daemon_log: Path::new("/s/daemon.log"),
            keyring_wait: false,
        }
    }

    fn link(reach: Reach) -> window::Link {
        let mut link = window::Link::new(reach.policy(None), false);
        link.apply(Event::Start);
        link
    }

    fn lost(reach: Reach) -> window::Link {
        let mut link = link(reach);
        link.apply(Event::Reached(1));
        link.apply(Event::Closed { attempt: 1, intended: false, at: SystemTime::now() });
        link
    }

    /// A host away says its word wherever it is shown — a wait, not in
    /// the attention colour.
    #[test]
    fn a_state_has_one_word() {
        let status = of(&lost(Reach::Ssh { destination: "devbox".into() }), &facts());
        assert_eq!(status.word, t!("host-not-connected"));
        assert_eq!(status.need, Some(Kind::Note));
        assert!(!status.warns());
        assert_eq!(status.title, t!("host-cant-reach-title", host = "devbox"));
        assert_eq!(status.short, t!("activity-host-offline", host = "devbox"));
        assert_eq!(status.action, Some(Action::Retry));
        assert_ne!(status.head, status.word, "the page says since when");

        let status = of(&lost(Reach::Local), &facts());
        assert_eq!(status.word, t!("host-not-connected"));
    }

    /// This machine's daemon waiting at its start for the keyring's
    /// password window says what it waits for, not "Connecting…"; the
    /// word stays a wait (DM12b).
    #[test]
    fn a_start_waiting_for_the_keyring_says_so() {
        let here = link(Reach::Local);
        let alone = Context { several: false, keyring_wait: true, ..facts() };
        let status = of(&here, &alone);
        assert_eq!(status.title, t!("daemon-keyring-wait"));
        assert_eq!(status.detail, Some(t!("daemon-keyring-wait-detail")));
        assert_eq!(status.need, Some(Kind::Note));
        assert_eq!(
            of(&here, &Context { keyring_wait: true, ..facts() }).title,
            t!("daemon-keyring-wait-on", host = "devbox")
        );
        assert_eq!(of(&here, &Context { several: false, ..facts() }).title, t!("daemon-connecting"));
    }

    /// `ssh`'s words are shown as they came; molf's own reason is a
    /// sentence of the catalogue.
    #[test]
    fn ssh_words_go_in_their_block() {
        let mut far = link(Reach::Ssh { destination: "devbox".into() });
        let said = Failure::Said("devbox: Permission denied (publickey).".into());
        far.apply(Event::Failed(1, said, SystemTime::now()));
        let status = of(&far, &facts());
        assert_eq!(status.said.as_deref(), Some("devbox: Permission denied (publickey)."));
        assert_eq!(status.detail, None);
        let policy = Policy { quick: Duration::ZERO, ..Reach::Ssh { destination: "x".into() }.policy(None) };
        let mut far = window::Link::new(policy, true);
        far.apply(Event::Start);
        far.apply(Event::Failed(1, Failure::NoAnswer, SystemTime::now()));
        let status = of(&far, &facts());
        assert_eq!((status.said, status.detail), (None, Some(Failure::NoAnswer.describe())));
    }

    /// Another build here offers Reopen, there the one action that
    /// replaces; neither says that anything will close.
    #[test]
    fn another_build_offers_reopen_here_and_bring_there() {
        let other = || Refusal::OtherBuild { daemon: "a".into(), this: "b".into() };
        let mut here = link(Reach::Local);
        here.apply(window::Event::Refused(1, other()));
        let status = of(&here, &facts());
        assert_eq!(status.word, t!("host-action-needed"));
        assert!(status.warns());
        assert_eq!((status.title, status.detail), (t!("window-other-build"), None));
        assert_eq!(status.action, Some(Action::Reopen));
        let mut far = link(Reach::Ssh { destination: "x".into() });
        far.apply(window::Event::Refused(1, other()));
        assert!(of(&far, &facts()).action.is_some_and(Action::replaces));
    }
}
