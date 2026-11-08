//! How a host stands, as every client shows it (D236, D246, D254, D260,
//! D342): what the person has to do about it — the kind of its Activity
//! entry — why, and the one thing to do. A function of the link. The words
//! are each client's own (the window's catalogue, the phone's resources);
//! what they say is decided here once. Where it is said is not: a host's
//! standing is one entry, drawn wherever a client draws entries.

use crate::link::{Failure, Link, LinkState, Refusal};
pub use molf_proto::activity::Kind;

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
    /// This machine's daemon is of another build, and this window did not
    /// replace it: builds are not ordered, so neither is called newer
    /// (DM13–DM20, D313).
    OtherBuildHere,
    /// Another host's daemon is of another build: replacing it with this
    /// build's ends nothing, its sessions live in holders.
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
    /// Replace a daemon of another build with this build's: nothing ends.
    Bring,
    /// Start this window again as the build of this machine's daemon.
    Reopen,
    /// Pair the phone with the host anew (D250).
    Pair,
}

impl Action {
    /// Whether the try replaces a daemon of another build there.
    pub fn replaces(self) -> bool {
        self == Action::Bring
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    /// What the person has to do: `None` while it is simply connected.
    /// A wait is a note; what only the person can settle asks for them; a
    /// daemon here that did not come up, or a copy that did not get there,
    /// is a try that failed.
    pub need: Option<Kind>,
    pub reason: Reason,
    pub action: Option<Action>,
}

impl Standing {
    pub fn connected(&self) -> bool {
        self.need.is_none()
    }

    /// Whether only the person can settle it — or a try of theirs failed:
    /// the words of the row say "Action needed" rather than "Not connected"
    /// (D254).
    pub fn wants_person(&self) -> bool {
        matches!(self.need, Some(Kind::Action | Kind::Failure))
    }
}

/// How the host of `link` stands.
pub fn of(link: &Link) -> Standing {
    // A restart's first seconds look like what they are about to be again.
    if link.in_grace() {
        return standing(&LinkState::Connected, link.policy().local, false);
    }
    standing(link.state(), link.policy().local, link.trying())
}

/// `of`, from the parts of the link it reads: the state, whether the link
/// is the client's own daemon's, and whether a try is under way.
fn standing(state: &LinkState, local: bool, trying: bool) -> Standing {
    use Kind::{Action as Act, Failure as Failed, Note, Progress};
    let standing = |need, reason, action| Standing { need: Some(need), reason, action };
    match state {
        LinkState::Connected => Standing { need: None, reason: Reason::Connected, action: None },
        LinkState::Connecting => standing(Note, Reason::Connecting, None),
        // A wait: the link tries again by itself (D254).
        LinkState::Reconnecting => {
            let reason = if trying { Reason::Retrying } else { Reason::Away };
            standing(Note, reason, Some(Action::Retry))
        }
        // This machine's daemon that did not come up, another window in
        // its seat, a daemon that did not list: a try that failed, which
        // restarting molf is the way past.
        LinkState::Failed(_) => standing(Failed, Reason::Failed, None),
        LinkState::SeatTaken => standing(Failed, Reason::SeatTaken, None),
        LinkState::NoSessionList(_) => standing(Failed, Reason::NoSessionList, None),
        // Stopped on purpose is not trouble: Start is there, nothing asks
        // for it (D260).
        LinkState::Stopped => standing(Note, Reason::Stopped, Some(Action::Start)),
        // A daemon of another build is replaced by no window but at the
        // window's start: a window here that did not replace it is
        // reopened as the daemon's build, and another host is given this
        // build without a loss.
        LinkState::Refused(Refusal::OtherBuild { .. }) if local => {
            standing(Act, Reason::OtherBuildHere, Some(Action::Reopen))
        }
        LinkState::Refused(Refusal::OtherBuild { .. }) => standing(Act, Reason::OtherBuildKept, Some(Action::Bring)),
        LinkState::Refused(Refusal::ServerMissing { .. }) => standing(Act, Reason::ServerMissing, Some(Action::Retry)),
        // A phone no longer paired gets in only by pairing anew (D250).
        LinkState::SignInFailed(Failure::NotLetIn(_)) => standing(Act, Reason::NotLetIn, Some(Action::Pair)),
        LinkState::SignInFailed(_) => standing(Act, Reason::SignInFailed, Some(Action::Retry)),
        LinkState::InstallFailed { .. } => standing(Failed, Reason::InstallFailed, Some(Action::Retry)),
        LinkState::Installing { .. } => standing(Progress, Reason::Installing, None),
        // Out of sight: nobody looks, and the return tries at once.
        LinkState::Paused => standing(Note, Reason::Paused, Some(Action::Retry)),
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

    /// Every state of the link is one of the four kinds or connected, by
    /// D260's rule: wait, or act — and only acting asks for anything but
    /// Try again or Start.
    #[test]
    fn every_state_is_a_kind() {
        use Kind::{Action as Act, Failure as Failed, Note, Progress};
        let other = || Refusal::OtherBuild { daemon: "a".into(), this: "b".into() };
        let said = crate::link::Failure::Said("Permission denied (publickey).".into());
        let cases = [
            (LinkState::Connected, None, Reason::Connected, None),
            (LinkState::Connecting, Some(Note), Reason::Connecting, None),
            (LinkState::Reconnecting, Some(Note), Reason::Away, Some(Action::Retry)),
            (LinkState::Paused, Some(Note), Reason::Paused, Some(Action::Retry)),
            (LinkState::Stopped, Some(Note), Reason::Stopped, Some(Action::Start)),
            (
                LinkState::Installing { sent: 40, size: 100, missing: missing() },
                Some(Progress),
                Reason::Installing,
                None,
            ),
            (LinkState::SeatTaken, Some(Failed), Reason::SeatTaken, None),
            (LinkState::NoSessionList(None), Some(Failed), Reason::NoSessionList, None),
            (LinkState::Failed(crate::link::Failure::Here("refused".into())), Some(Failed), Reason::Failed, None),
            (LinkState::Refused(other()), Some(Act), Reason::OtherBuildKept, Some(Action::Bring)),
            (LinkState::Refused(missing()), Some(Act), Reason::ServerMissing, Some(Action::Retry)),
            (LinkState::SignInFailed(said.clone()), Some(Act), Reason::SignInFailed, Some(Action::Retry)),
            (
                LinkState::SignInFailed(crate::link::Failure::NotLetIn("bad certificate".into())),
                Some(Act),
                Reason::NotLetIn,
                Some(Action::Pair),
            ),
            (
                LinkState::InstallFailed { failure: said, missing: missing() },
                Some(Failed),
                Reason::InstallFailed,
                Some(Action::Retry),
            ),
        ];
        for (state, need, reason, action) in cases {
            let standing = standing(&state, false, false);
            assert_eq!((standing.need, standing.reason, standing.action), (need, reason, action), "{state:?}");
        }
    }

    /// A try under way after a loss is told from the wait between tries;
    /// both are a wait.
    #[test]
    fn a_retry_under_way_is_still_a_wait() {
        let standing = standing(&LinkState::Reconnecting, false, true);
        assert_eq!((standing.need, standing.reason), (Some(Kind::Note), Reason::Retrying));
    }

    /// A host away is a wait, here or there, with Try again.
    #[test]
    fn a_host_away() {
        let mut far = link(false);
        far.apply(Event::Failed(1, crate::link::Failure::NoAnswer, SystemTime::UNIX_EPOCH));
        assert_eq!(of(&far), Standing { need: Some(Kind::Note), reason: Reason::Away, action: Some(Action::Retry) });
        let mut here = link(true);
        here.apply(Event::Reached(1));
        here.apply(Event::Closed { attempt: 1, intended: false, at: SystemTime::UNIX_EPOCH });
        assert_eq!(of(&here).need, Some(Kind::Note));
    }

    /// Another build asks for the one action that replaces there, and for
    /// Reopen here.
    #[test]
    fn another_build_asks_to_bring_this_one() {
        let mut far = link(false);
        far.apply(window::Event::Refused(1, Refusal::OtherBuild { daemon: "a".into(), this: "b".into() }));
        let standing = of(&far);
        assert_eq!(standing.need, Some(Kind::Action));
        assert!(standing.action.is_some_and(Action::replaces));
        let mut here = link(true);
        here.apply(window::Event::Refused(1, Refusal::OtherBuild { daemon: "a".into(), this: "b".into() }));
        assert_eq!(of(&here).action, Some(Action::Reopen));
    }
}
