//! How a host stands, as every client shows it (D236, D246, D254,
//! D260): which of three kinds it is, why, the one thing to do about it,
//! and where it is said — a function of the link. The words are each
//! client's own (the window's catalogue, the phone's resources); what they
//! say is decided here once.
//!
//! The kind is what the person reads in a row: wait, or act (D254). The
//! level is D157's: what notifications will be coloured and placed by.

use crate::link::{Failure, Link, LinkState, Refusal};

/// What the person reads beside a host: whether to wait or to act
/// (D254). Everything finer is the reason, said where they look closer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Connected,
    /// Nothing for the person to do but wait — or start, on purpose,
    /// what was stopped on purpose.
    NotConnected,
    /// Only the person can settle it: sign in, put molf there, replace a
    /// daemon of another build, pair the phone again.
    ActionNeeded,
}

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

/// Why it stands so: the link's state without its data, and a try under
/// way told from the wait between tries. Each client words it; the data a
/// reason needs (`ssh`'s words, a path) the client reads from the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Connected,
    /// The first try, or one asked for.
    Connecting,
    /// Lost or out of reach, and the next try is under way.
    Retrying,
    /// Lost or out of reach, between tries.
    Away,
    /// Let go while the client is out of sight (MB7).
    Paused,
    Stopped,
    Installing,
    SeatTaken,
    NoSessionList,
    /// This machine's daemon could not be reached or started, or a
    /// host tried from "Add a host" could not be.
    Failed,
    OtherBuild,
    /// This machine's daemon is of another build, keeps its sessions, and
    /// this window did not replace it: builds are not ordered, so neither
    /// is called newer (holders.md, D313).
    OtherBuildHere,
    /// Another host's daemon is of another build and keeps its sessions:
    /// replacing it with this build's ends nothing.
    OtherBuildKept,
    ServerMissing,
    SignInFailed,
    /// The daemon would not let the phone in: it is no longer paired there
    /// (D250).
    NotLetIn,
    InstallFailed,
}

/// The one thing to do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Try the link again now.
    Retry,
    /// Start a daemon stopped on purpose.
    Start,
    /// Stop a daemon of another build for this one (D204): its sessions
    /// end with it.
    Restart,
    /// Replace a daemon of another build that keeps its sessions with this
    /// build's: nothing ends.
    Bring,
    /// Start this window again as the build of this machine's daemon.
    Reopen,
    /// Pair the phone with the host anew (D250).
    Pair,
}

impl Action {
    /// Whether the try replaces a daemon of another build there.
    pub fn replaces(self) -> bool {
        matches!(self, Action::Restart | Action::Bring)
    }

    /// Whether a yes ends sessions: asked where the way out is as near.
    pub fn ends_sessions(self) -> bool {
        self == Action::Restart
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    pub kind: Kind,
    pub reason: Reason,
    pub level: Level,
    pub action: Option<Action>,
    /// The daemon beside the client leaves it nothing to show: the
    /// client's own bar says why.
    pub bar: bool,
    /// Said apart from the rows (D211): at the foot of the window's list. A
    /// host merely away whose rows are listed has none — its rows say
    /// so.
    pub foot: bool,
}

/// How the host of `link` stands; `listed` — whether any of its
/// sessions are in the client's list.
pub fn of(link: &Link, listed: bool) -> Standing {
    // A restart's first seconds look like what they are about to be again.
    if link.in_grace() {
        return standing(&LinkState::Connected, link.policy().local, listed, false);
    }
    standing(link.state(), link.policy().local, listed, link.trying())
}

/// `of`, from the parts of the link it reads: the state, whether the link
/// is the client's own daemon's, and whether a try is under way.
fn standing(state: &LinkState, local: bool, listed: bool, trying: bool) -> Standing {
    use Kind::{ActionNeeded, NotConnected};
    let away = !local && !listed;
    let standing = |kind, reason, level, action| Standing { kind, reason, level, action, bar: false, foot: false };
    match state {
        LinkState::Connected => standing(Kind::Connected, Reason::Connected, Level::Done, None),
        LinkState::Connecting => {
            Standing { bar: local, foot: away, ..standing(NotConnected, Reason::Connecting, Level::Info, None) }
        }
        // The daemon beside the client is back within a second, started
        // anew if it crashed (D157: the bar's reconnecting is a fact);
        // another host away is something wrong while work goes on —
        // but still a wait: the link tries again by itself (D254).
        LinkState::Reconnecting => {
            let reason = if trying { Reason::Retrying } else { Reason::Away };
            let level = if local { Level::Info } else { Level::Attention };
            Standing { bar: local, foot: away, ..standing(NotConnected, reason, level, Some(Action::Retry)) }
        }
        // This machine's daemon that did not come up, another window in
        // its seat, a daemon that did not list: nothing the person can
        // settle from here but restarting molf, which is no fix — said as
        // a wait, as D260 has it.
        LinkState::Failed(_) => Standing { bar: local, ..standing(NotConnected, Reason::Failed, Level::Error, None) },
        LinkState::SeatTaken => {
            Standing { bar: local, ..standing(NotConnected, Reason::SeatTaken, Level::Error, None) }
        }
        LinkState::NoSessionList(_) => {
            Standing { bar: local, ..standing(NotConnected, Reason::NoSessionList, Level::Error, None) }
        }
        // Stopped on purpose is not trouble: Start is there, nothing asks
        // for it (D260).
        LinkState::Stopped => {
            Standing { foot: true, ..standing(NotConnected, Reason::Stopped, Level::Info, Some(Action::Start)) }
        }
        // A daemon that keeps its sessions is replaced by no window but at
        // the window's start: a window here that did not replace it is
        // reopened as the daemon's build, and another host is given this
        // build without a loss.
        LinkState::Refused(Refusal::OtherBuild { keeps: true, .. }) if local => Standing {
            foot: true,
            ..standing(ActionNeeded, Reason::OtherBuildHere, Level::Attention, Some(Action::Reopen))
        },
        LinkState::Refused(Refusal::OtherBuild { keeps: true, .. }) => Standing {
            foot: true,
            ..standing(ActionNeeded, Reason::OtherBuildKept, Level::Attention, Some(Action::Bring))
        },
        LinkState::Refused(Refusal::OtherBuild { .. }) => Standing {
            foot: true,
            ..standing(ActionNeeded, Reason::OtherBuild, Level::Attention, Some(Action::Restart))
        },
        LinkState::Refused(Refusal::ServerMissing { .. }) => Standing {
            foot: true,
            ..standing(ActionNeeded, Reason::ServerMissing, Level::Attention, Some(Action::Retry))
        },
        // A phone no longer paired gets in only by pairing anew (D250).
        LinkState::SignInFailed(Failure::NotLetIn(_)) => {
            Standing { foot: true, ..standing(ActionNeeded, Reason::NotLetIn, Level::Attention, Some(Action::Pair)) }
        }
        LinkState::SignInFailed(_) => Standing {
            foot: true,
            ..standing(ActionNeeded, Reason::SignInFailed, Level::Attention, Some(Action::Retry))
        },
        LinkState::InstallFailed { .. } => Standing {
            foot: true,
            ..standing(ActionNeeded, Reason::InstallFailed, Level::Attention, Some(Action::Retry))
        },
        LinkState::Installing { .. } => {
            Standing { foot: true, ..standing(NotConnected, Reason::Installing, Level::Info, None) }
        }
        // Out of sight: nobody looks, and the return tries at once.
        LinkState::Paused => standing(NotConnected, Reason::Paused, Level::Info, Some(Action::Retry)),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::link::{Event, Policy, window};

    fn link(local: bool) -> window::Link {
        let policy = Policy {
            local,
            can_start: !local,
            install_on: None,
            quick: Duration::from_secs(5),
            after_loss: Duration::from_secs(5),
            grace: Duration::ZERO,
            list_wait: None,
        };
        let mut link = window::Link::new(policy, false);
        link.apply(Event::Start);
        link
    }

    fn missing() -> Refusal {
        Refusal::ServerMissing { build: "b".into(), platform: "Darwin arm64".into(), path: "~/.molf/b".into() }
    }

    /// Every state of the link is one of three kinds, by D260's rule: wait,
    /// or act — and only acting asks for anything but Try again or Start.
    #[test]
    fn every_state_is_one_of_three_kinds() {
        use Kind::*;
        let other = Refusal::OtherBuild { daemon: "a".into(), this: "b".into(), sessions: Some(2), keeps: false };
        let said = Failure::Said("Permission denied (publickey).".into());
        let cases = [
            (LinkState::Connected, Connected, Reason::Connected, None),
            (LinkState::Connecting, NotConnected, Reason::Connecting, None),
            (LinkState::Reconnecting, NotConnected, Reason::Away, Some(Action::Retry)),
            (LinkState::Paused, NotConnected, Reason::Paused, Some(Action::Retry)),
            (LinkState::Stopped, NotConnected, Reason::Stopped, Some(Action::Start)),
            (LinkState::Installing { done: 40, missing: missing() }, NotConnected, Reason::Installing, None),
            (LinkState::SeatTaken, NotConnected, Reason::SeatTaken, None),
            (LinkState::NoSessionList(None), NotConnected, Reason::NoSessionList, None),
            (LinkState::Failed(Failure::Here("refused".into())), NotConnected, Reason::Failed, None),
            (LinkState::Refused(other), ActionNeeded, Reason::OtherBuild, Some(Action::Restart)),
            (LinkState::Refused(missing()), ActionNeeded, Reason::ServerMissing, Some(Action::Retry)),
            (LinkState::SignInFailed(said.clone()), ActionNeeded, Reason::SignInFailed, Some(Action::Retry)),
            (
                LinkState::SignInFailed(Failure::NotLetIn("bad certificate".into())),
                ActionNeeded,
                Reason::NotLetIn,
                Some(Action::Pair),
            ),
            (
                LinkState::InstallFailed { failure: said, missing: missing() },
                ActionNeeded,
                Reason::InstallFailed,
                Some(Action::Retry),
            ),
        ];
        for (state, kind, reason, action) in cases {
            let standing = standing(&state, false, true, false);
            assert_eq!((standing.kind, standing.reason, standing.action), (kind, reason, action), "{state:?}");
        }
    }

    /// A try under way after a loss is told from the wait between tries;
    /// both are a wait.
    #[test]
    fn a_retry_under_way_is_still_a_wait() {
        let standing = standing(&LinkState::Reconnecting, false, true, true);
        assert_eq!((standing.kind, standing.reason), (Kind::NotConnected, Reason::Retrying));
    }

    /// A host away: Try again; only another host with no rows has
    /// a line at the foot, and this machine's bar says it. Away is still a
    /// wait, though another host's is a matter of attention (D157).
    #[test]
    fn a_host_away() {
        let mut far = link(false);
        far.apply(Event::Failed(1, Failure::NoAnswer, SystemTime::UNIX_EPOCH));
        assert_eq!(
            of(&far, false),
            Standing {
                kind: Kind::NotConnected,
                reason: Reason::Away,
                level: Level::Attention,
                action: Some(Action::Retry),
                bar: false,
                foot: true
            }
        );
        assert!(!of(&far, true).foot, "its rows say it");
        let mut here = link(true);
        here.apply(Event::Reached(1));
        here.apply(Event::Closed { attempt: 1, intended: false, at: SystemTime::UNIX_EPOCH });
        let standing = of(&here, false);
        assert_eq!((standing.level, standing.bar, standing.foot), (Level::Info, true, false));
    }

    /// Another build asks for the one action that replaces.
    #[test]
    fn another_build_asks_for_a_restart() {
        let mut far = link(false);
        far.apply(window::Event::Refused(
            1,
            Refusal::OtherBuild { daemon: "a".into(), this: "b".into(), sessions: Some(2), keeps: false },
        ));
        let standing = of(&far, true);
        assert_eq!(standing.kind, Kind::ActionNeeded);
        assert!(standing.action.is_some_and(Action::replaces));
        assert!(standing.foot);
    }
}
