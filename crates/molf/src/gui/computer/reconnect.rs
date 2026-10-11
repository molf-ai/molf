//! How a line is kept (PR16, D222): where it stands, and after a failure or
//! a loss what comes next — another try in so long, the window opened to
//! say why, molf switched off, or nothing until the person acts. No GPUI:
//! the shell carries out the answer, the tests read it.

use std::time::{Duration, SystemTime};

use super::{line::LinkState, link::Failure, origin::Origin};

/// How long after this machine's line was lost the next attempt is made. A
/// daemon that crashed is started again; one that was told to stop is not.
pub const RECONNECT_AFTER: Duration = Duration::from_secs(1);
/// The same for another computer (`Origin::base_delay`).
pub const RECONNECT_REMOTE: Duration = Duration::from_secs(5);
/// After `QUICK_TRIES` quick tries, an unreachable computer is tried once a
/// minute (D222): a machine switched off for the day is not knocked on
/// every five seconds.
pub const RECONNECT_SLOW: Duration = Duration::from_secs(60);
pub const QUICK_TRIES: u32 = 3;
/// Attempts at starting the next daemon after a restart. The old one holds
/// its lock until its process is gone, and a new one started before that
/// steps aside; a failed attempt is tried again.
const RESTART_TRIES: u8 = 10;

/// What the shell does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Connect again after this long, unless something else happened to
    /// the line meanwhile.
    RetryIn(Duration),
    /// molf is switched off: the window process ends.
    Quit,
    /// Without a window yet, the first one opens to say why.
    ShowWindow,
    /// Wait for the person.
    Nothing,
}

#[derive(Debug)]
pub struct Reconnect {
    state: LinkState,
    /// Failed tries in a row since the computer was last reached or asked
    /// for.
    tries: u32,
    /// Since when the computer has been out of reach, for "Offline since
    /// 14:02" on its page in the settings (D219).
    away_since: Option<SystemTime>,
    /// Why the computer could not be reached last time: `ssh`'s words or
    /// molf's own reason (D222).
    last_said: Option<Failure>,
    /// The daemon is being restarted from the settings window: its end is
    /// not the end of molf, and a new one is started (C13).
    restarting: bool,
    restart_tries: u8,
}

impl Default for Reconnect {
    fn default() -> Self {
        Reconnect {
            state: LinkState::Connecting,
            tries: 0,
            away_since: None,
            last_said: None,
            restarting: false,
            restart_tries: 0,
        }
    }
}

impl Reconnect {
    pub fn state(&self) -> &LinkState {
        &self.state
    }

    /// A change of where the line stands that is none of this machine's
    /// business: connected, refused, installing, without a list.
    pub fn set(&mut self, state: LinkState) {
        self.state = state;
    }

    pub fn state_mut(&mut self) -> &mut LinkState {
        &mut self.state
    }

    pub fn tries(&self) -> u32 {
        self.tries
    }

    pub fn away_since(&self) -> Option<SystemTime> {
        self.away_since
    }

    pub fn last_said(&self) -> Option<&Failure> {
        self.last_said.as_ref()
    }

    pub fn restarting(&self) -> bool {
        self.restarting
    }

    /// Whether a failure now is the next daemon of a restart not up yet,
    /// which is tried again without a word.
    pub fn restart_pending(&self) -> bool {
        self.restart_tries > 0
    }

    /// "Restart the daemon": its end is expected, and the next one is
    /// tried for until it is up.
    pub fn restart(&mut self) {
        self.restarting = true;
        self.restart_tries = RESTART_TRIES;
    }

    /// The person asked for a try: it is made at once, and the quick tries
    /// start over (D222).
    pub fn asked(&mut self) {
        self.state = LinkState::Connecting;
        self.tries = 0;
    }

    /// A daemon answered: nothing of the time away is left.
    pub fn connected(&mut self) {
        self.restart_tries = 0;
        self.away_since = None;
        self.last_said = None;
        self.tries = 0;
    }

    /// The line could not be made. `said_no`: the person answered no to
    /// what `ssh` asked in this try.
    pub fn failed(&mut self, origin: &Origin, failure: Failure, said_no: bool, now: SystemTime) -> Next {
        if self.restart_tries > 0 {
            self.restart_tries -= 1;
            self.state = LinkState::Reconnecting;
            return Next::RetryIn(RECONNECT_AFTER);
        }
        if origin.failure_shows_window() {
            self.state = LinkState::Failed(failure);
            return Next::ShowWindow;
        }
        if said_no || sign_in_refused(&failure) {
            self.state = LinkState::SignInFailed(failure);
            return Next::Nothing;
        }
        if origin.trial() {
            // Tried from "Add a computer": what ssh said is the answer,
            // and nothing is tried again behind it.
            self.state = LinkState::Failed(failure);
            return Next::Nothing;
        }
        // Unreachable is a state that passes: the machine wakes, the
        // network comes back (plan/remote.md) — quickly at first, then once
        // a minute (D222).
        self.last_said = Some(failure);
        self.tries += 1;
        self.state = LinkState::Reconnecting;
        self.away_since.get_or_insert(now);
        Next::RetryIn(if self.tries < QUICK_TRIES { origin.base_delay() } else { RECONNECT_SLOW })
    }

    /// The line closed; `intended` when the daemon said it was stopping.
    /// A restart's end was asked for, and the next daemon is started as
    /// after a crash.
    pub fn closed(&mut self, origin: &Origin, intended: bool, now: SystemTime) -> Next {
        let intended = intended && !std::mem::take(&mut self.restarting);
        match intended {
            // Normally `ShuttingDown` has already closed everything; this
            // is the same end for a daemon whose last words were lost.
            true if origin.shutdown_quits() => Next::Quit,
            // Stopped over there on purpose: not started again from here
            // behind the person's back (PR16).
            true => {
                self.state = LinkState::Stopped;
                Next::Nothing
            }
            false => {
                self.state = LinkState::Reconnecting;
                self.away_since.get_or_insert(now);
                Next::RetryIn(origin.base_delay())
            }
        }
    }

    /// Whether a try planned earlier is still wanted: nothing else has
    /// happened to the line since.
    pub fn retry_due(&self) -> bool {
        self.state == LinkState::Reconnecting
    }
}

/// What `ssh` says when it was not let in, as opposed to not getting
/// through: trying again by itself would only fail, or ask, again (D213).
/// Only `ssh`'s own words can say it did not let molf in.
fn sign_in_refused(failure: &Failure) -> bool {
    let Some(said) = failure.said() else { return false };
    ["Permission denied", "Host key verification failed", "Too many authentication failures"]
        .iter()
        .any(|words| said.contains(words))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::computer::origin::Seat;

    fn here() -> Origin {
        Origin::Here(Seat::default())
    }

    fn far() -> Origin {
        Origin::ssh("devbox".into(), false)
    }

    fn unreachable() -> Failure {
        Failure::Said("ssh: connect to host devbox port 22: No route to host".into())
    }

    /// D222: three quick tries, then once a minute; what ssh said and
    /// since when are kept until the computer answers.
    #[test]
    fn an_unreachable_computer_is_tried_quickly_then_once_a_minute() {
        let mut line = Reconnect::default();
        let (origin, t0) = (far(), SystemTime::UNIX_EPOCH);
        assert_eq!(line.failed(&origin, unreachable(), false, t0), Next::RetryIn(RECONNECT_REMOTE));
        let t1 = t0 + Duration::from_secs(5);
        assert_eq!(line.failed(&origin, unreachable(), false, t1), Next::RetryIn(RECONNECT_REMOTE));
        assert_eq!(line.failed(&origin, unreachable(), false, t1), Next::RetryIn(RECONNECT_SLOW));
        assert_eq!(line.failed(&origin, unreachable(), false, t1), Next::RetryIn(RECONNECT_SLOW));
        assert_eq!((line.tries(), line.away_since()), (4, Some(t0)));
        assert_eq!(line.last_said(), Some(&unreachable()));
        assert_eq!(line.state(), &LinkState::Reconnecting);

        line.asked();
        assert_eq!(line.tries(), 0, "asked for: quick tries again");
        assert_eq!(line.failed(&origin, unreachable(), false, t1), Next::RetryIn(RECONNECT_REMOTE));
        line.connected();
        assert_eq!((line.tries(), line.away_since(), line.last_said()), (0, None, None));
    }

    /// This machine's daemon failing to start leaves the window nothing to
    /// show but why; it is not tried again by itself.
    #[test]
    fn this_machines_failure_opens_the_window() {
        let mut line = Reconnect::default();
        let failure = Failure::Daemon("no socket".into());
        assert_eq!(line.failed(&here(), failure.clone(), false, SystemTime::UNIX_EPOCH), Next::ShowWindow);
        assert_eq!(line.state(), &LinkState::Failed(failure));
    }

    /// D213: a refused sign-in or a no to `ssh`'s question is not tried
    /// again; nor is a computer being tried from "Add a computer" (D221).
    #[test]
    fn a_refused_sign_in_and_a_trial_wait_for_the_person() {
        let now = SystemTime::UNIX_EPOCH;
        let denied = Failure::Said("user@devbox: Permission denied (publickey).".into());
        let mut line = Reconnect::default();
        assert_eq!(line.failed(&far(), denied.clone(), false, now), Next::Nothing);
        assert_eq!(line.state(), &LinkState::SignInFailed(denied));

        let mut line = Reconnect::default();
        assert_eq!(line.failed(&far(), unreachable(), true, now), Next::Nothing, "the person said no");
        assert!(matches!(line.state(), LinkState::SignInFailed(_)));

        let mut line = Reconnect::default();
        assert_eq!(line.failed(&Origin::ssh("bad-host".into(), true), unreachable(), false, now), Next::Nothing);
        assert_eq!(line.state(), &LinkState::Failed(unreachable()));
        assert_eq!(line.tries(), 0);
    }

    /// C13: after "Restart the daemon" the end is not molf's, and the next
    /// daemon is tried for, every second, while the old one steps aside.
    #[test]
    fn a_restart_tries_for_the_next_daemon() {
        let now = SystemTime::UNIX_EPOCH;
        let mut line = Reconnect::default();
        line.restart();
        assert!(line.restarting());
        assert_eq!(line.closed(&here(), true, now), Next::RetryIn(RECONNECT_AFTER), "not a quit");
        assert!(!line.restarting());
        for _ in 0..RESTART_TRIES {
            assert_eq!(
                line.failed(&here(), Failure::Daemon("busy".into()), false, now),
                Next::RetryIn(RECONNECT_AFTER)
            );
        }
        assert_eq!(line.failed(&here(), Failure::Daemon("busy".into()), false, now), Next::ShowWindow);
    }

    /// PR16, D105: stopped on purpose, this machine's daemon takes molf
    /// with it, another computer's waits to be started; lost, either is
    /// tried again after its own delay.
    #[test]
    fn a_closed_line_quits_waits_or_tries_again() {
        let now = SystemTime::UNIX_EPOCH;
        let mut line = Reconnect::default();
        assert_eq!(line.closed(&here(), true, now), Next::Quit);
        let mut line = Reconnect::default();
        assert_eq!(line.closed(&far(), true, now), Next::Nothing);
        assert_eq!(line.state(), &LinkState::Stopped);
        assert!(!line.retry_due());

        let mut line = Reconnect::default();
        assert_eq!(line.closed(&here(), false, now), Next::RetryIn(RECONNECT_AFTER));
        assert_eq!(line.closed(&far(), false, now), Next::RetryIn(RECONNECT_REMOTE));
        assert!(line.retry_due());
        assert_eq!(line.away_since(), Some(now));
    }

    /// Only `ssh`'s own words can say it refused the sign-in.
    #[test]
    fn only_ssh_can_refuse_a_sign_in() {
        assert!(sign_in_refused(&Failure::Said("Host key verification failed.".into())));
        assert!(!sign_in_refused(&Failure::NoSsh("Permission denied".into())));
    }
}
