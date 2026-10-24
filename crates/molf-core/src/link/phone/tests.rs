//! The phone's link by sequences of events: a link lost and made again, a
//! new network, the trips to the background — and the scenarios of the
//! review of 2026-10-12 (D238, D250).

use std::time::Duration;

use super::*;
use crate::{
    link::{Effect as E, Event as L, Failure, Timer},
    retry::QUICK,
};

const T0: SystemTime = SystemTime::UNIX_EPOCH;
const GRACE: Duration = Duration::from_secs(30);

fn phone() -> Link {
    Link::new(Policy {
        local: false,
        can_start: false,
        install_on: None,
        quick: QUICK,
        after_loss: Duration::ZERO,
        grace: GRACE,
        list_wait: Some(Duration::from_secs(10)),
    })
}

fn unreachable() -> Failure {
    Failure::Unreachable("no route".into())
}

fn changed() -> Effect {
    Effect::Link(E::Changed)
}

/// The link started and its try failed `n` times in a row.
fn away(mut link: Link, n: usize) -> Link {
    link.apply(L::Start);
    for _ in 0..n {
        let a = link.attempt();
        link.apply(L::Failed(a, unreachable(), T0));
        link.apply(L::Fired(Timer::Retry(a), T0));
    }
    link
}

/// Connected and listed, as a link that serves.
fn serving() -> Link {
    let mut link = phone();
    link.apply(L::Start);
    link.apply(L::Reached(1));
    link.apply(L::Synced(1, Ok(()), T0));
    assert!(link.connected());
    link
}

fn connects(effects: &[Effect]) -> Vec<Attempt> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Link(E::Connect { attempt, .. }) => Some(*attempt),
            _ => None,
        })
        .collect()
}

fn waits(effects: &[Effect]) -> Vec<Duration> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Link(E::Schedule(Timer::Retry(_), wait)) => Some(*wait),
            _ => None,
        })
        .collect()
}

/// The phone (D238, MB7): a lost link is made again at once; out of reach,
/// the window's pace; the network changing starts the quick tries over. A
/// daemon stopped on purpose cannot be started from here, and is tried for.
#[test]
fn the_phone_reconnects_at_once_and_on_a_new_network() {
    let mut link = serving();
    assert_eq!(
        link.apply(L::Closed { attempt: 1, intended: false, at: T0 }),
        [Effect::Link(E::Connect { attempt: 2, replace: false, start: true }), changed()]
    );
    assert_eq!(waits(&link.apply(L::Failed(2, unreachable(), T0))), [QUICK]);
    assert_eq!(link.state(), &LinkState::Reconnecting);
    assert_eq!(connects(&link.apply(Event::NetworkChanged)), [3]);
    assert_eq!(link.tries(), 0);

    let mut link = serving();
    let effects = link.apply(Event::NetworkChanged);
    assert_eq!(effects[0], Effect::Link(E::Disconnect), "a socket that may only look open");
    assert_eq!(connects(&effects), [3]);
    assert_eq!(link.apply(L::Closed { attempt: 1, intended: false, at: T0 }), [], "its close is stale");

    let mut link = serving();
    assert_eq!(connects(&link.apply(L::Closed { attempt: 1, intended: true, at: T0 })), [2]);
    assert_eq!(link.state(), &LinkState::Connecting);
}

/// D250: a tap on "Can't reach" is Try again; a daemon that does not let
/// the phone in is not knocked on again.
#[test]
fn the_phone_tries_on_a_tap_and_knows_a_refusal() {
    let mut link = away(phone(), 3);
    assert_eq!(link.tries(), 3);
    assert_eq!(connects(&link.apply(L::TryNow { replace: false })), [5]);
    assert_eq!(link.tries(), 0);
    let effects = link.apply(L::Failed(5, Failure::NotLetIn("revoked".into()), T0));
    assert!(waits(&effects).is_empty(), "no more tries");
    assert!(matches!(link.state(), LinkState::SignInFailed(Failure::NotLetIn(_))));
}

/// MB7, D126: in the background the connection is kept for the grace, then
/// let go; a lost link stays lost until the return, which pings a kept one
/// and makes a let-go one again.
#[test]
fn the_phone_in_the_background() {
    let mut link = serving();
    assert_eq!(link.apply(Event::Backgrounded), [Effect::Detach, Effect::Grace(1, GRACE)]);
    assert_eq!(link.apply(Event::Foreground), [Effect::Ping(1)], "back within the grace");
    assert_eq!(link.apply(Event::GraceOver(1)), [], "that trip is over");
    assert_eq!(link.apply(Event::Pinged(1, true)), [Effect::Resume { whole: false }]);

    link.apply(Event::Backgrounded);
    let effects = link.apply(Event::GraceOver(3));
    assert_eq!(effects[0], Effect::Link(E::Disconnect));
    assert_eq!(link.state(), &LinkState::Paused);
    assert_eq!(connects(&link.apply(Event::Foreground)), [3]);

    // A ping on the return that goes unanswered: made again.
    let mut link = serving();
    link.apply(Event::Backgrounded);
    link.apply(Event::Foreground);
    let effects = link.apply(Event::Pinged(1, false));
    assert_eq!(effects[0], Effect::Link(E::Disconnect));
    assert_eq!(connects(&effects), [3]);

    // Lost out of sight: not made again until the return.
    let mut link = serving();
    link.apply(Event::Backgrounded);
    assert_eq!(link.apply(L::Closed { attempt: 1, intended: false, at: T0 }), [changed()]);
    assert_eq!(link.state(), &LinkState::Paused);
    assert_eq!(connects(&link.apply(Event::Foreground)), [2]);
}

/// A try that comes through while the phone is out of sight is let go after
/// the grace like any other.
#[test]
fn a_line_made_in_the_background_has_its_grace() {
    let mut link = phone();
    link.apply(L::Start);
    link.apply(Event::Backgrounded);
    let effects = link.apply(L::Reached(1));
    assert!(effects.contains(&Effect::Grace(1, GRACE)));
}

/// A link that comes up out of sight sends no screens; the return's ping
/// attaches every showing, since none was attached on it — once, and not
/// on a connection that replaced it.
#[test]
fn a_line_made_in_the_background_waits_for_the_return_to_show() {
    let mut link = phone();
    link.apply(L::Start);
    link.apply(Event::Backgrounded);
    link.apply(L::Reached(1));
    let effects = link.apply(L::Synced(1, Ok(()), T0));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Resume { .. })), "{effects:?}");
    assert_eq!(link.apply(Event::Foreground), [Effect::Ping(1)]);
    assert_eq!(link.apply(Event::Pinged(1, true)), [Effect::Resume { whole: true }]);
    link.apply(Event::Backgrounded);
    link.apply(Event::Foreground);
    assert_eq!(link.apply(Event::Pinged(1, true)), [Effect::Resume { whole: false }], "owed once");

    let mut link = phone();
    link.apply(L::Start);
    link.apply(Event::Backgrounded);
    link.apply(L::Reached(1));
    link.apply(L::Synced(1, Ok(()), T0));
    link.apply(Event::NetworkChanged);
    link.apply(Event::Foreground);
    let a = link.attempt();
    link.apply(L::Reached(a));
    assert!(link.apply(L::Synced(a, Ok(()), T0)).contains(&Effect::Resume { whole: true }), "a new connection");
}

/// The review of 2026-10-12, on the phone: a list that fails, or never
/// comes over a socket that only looks open, is a broken link — let go and
/// tried again at the pace of a host out of reach, not left serving
/// nothing.
#[test]
fn a_line_without_its_list_is_made_again() {
    let mut link = phone();
    link.apply(L::Start);
    let effects = link.apply(L::Reached(1));
    assert_eq!(
        effects[..2],
        [Effect::Link(E::Subscribe(1)), Effect::Link(E::Schedule(Timer::List(1), Duration::from_secs(10)))]
    );
    let effects = link.apply(L::Fired(Timer::List(1), T0));
    assert_eq!(effects[0], Effect::Link(E::Disconnect));
    assert_eq!(waits(&effects), [QUICK]);
    assert_eq!(link.state(), &LinkState::Reconnecting);
    let a = link.attempt();
    assert_eq!(connects(&link.apply(L::Fired(Timer::Retry(a), T0))), [a + 1]);

    let mut link = serving();
    assert_eq!(link.apply(L::Fired(Timer::List(1), T0)), [], "listed in time");
    let mut link = phone();
    link.apply(L::Start);
    link.apply(L::Reached(1));
    let effects = link.apply(L::Synced(1, Err(None), T0));
    assert_eq!(effects[0], Effect::Link(E::Disconnect));
    assert_eq!(waits(&effects), [QUICK]);
}

/// Whatever comes after the client said it is going is nothing.
#[test]
fn a_leaving_client_tries_nothing() {
    let mut link = serving();
    link.apply(L::Leaving);
    assert_eq!(link.apply(Event::Foreground), []);
}

/// holders.md: a daemon that says it restarts is tried for at once and
/// then at the restart's pause, not at the pace of a host out of reach;
/// for its first seconds the host reads as connected, and the end of that
/// quiet is said like a change.
#[test]
fn a_restart_is_tried_for_and_quiet_for_its_first_seconds() {
    use crate::link::{RESTART_GRACE, RESTART_PAUSE, RESTART_TRIES};
    let mut link = serving();
    let restarted = link.apply(L::Restart);
    assert!(restarted.contains(&Effect::Link(E::Schedule(Timer::Grace, RESTART_GRACE))), "{restarted:?}");
    let a = link.attempt();
    // Its close is no stop on purpose, whatever the daemon said.
    let closed = link.apply(L::Closed { attempt: a, intended: true, at: T0 });
    assert_eq!(connects(&closed), [a + 1], "the next daemon, at once");
    assert_eq!(crate::status::of(&link, true).kind, crate::status::Kind::Connected);
    // The phone starts no daemon either way; past the hold its tries count.
    link.apply(L::Fired(Timer::Hold, T0));
    for _ in 0..RESTART_TRIES {
        let a = link.attempt();
        assert_eq!(waits(&link.apply(L::Failed(a, unreachable(), T0))), [RESTART_PAUSE]);
        assert_eq!(connects(&link.apply(L::Fired(Timer::Retry(a), T0))), [a + 1]);
    }
    assert_eq!(crate::status::of(&link, true).kind, crate::status::Kind::Connected, "still quiet");
    assert!(link.apply(L::Fired(Timer::Grace, T0)).contains(&changed()), "the end of the quiet is drawn");
    assert_eq!(crate::status::of(&link, true).kind, crate::status::Kind::NotConnected);
    // The tries spent, a host out of reach.
    let a = link.attempt();
    assert_eq!(waits(&link.apply(L::Failed(a, unreachable(), T0))), [QUICK]);
}

/// The grace's time running out while the next daemon is reached and its
/// list is on its way ends nothing: the list ends it, and the host never
/// reads as not connected in between (measured on the emulator, 2026-10-23:
/// a frame of "Not connected" in 8 of 12 `molf --restart`). A list that
/// never comes ends it with the connection that did not bring it.
#[test]
fn a_restart_reached_at_the_end_of_its_grace_waits_for_the_list() {
    let mut link = serving();
    link.apply(L::Restart);
    let a = link.attempt();
    link.apply(L::Closed { attempt: a, intended: true, at: T0 });
    let next = link.attempt();
    link.apply(L::Reached(next));
    assert!(!link.apply(L::Fired(Timer::Grace, T0)).contains(&changed()), "nothing to draw yet");
    assert_eq!(crate::status::of(&link, true).kind, crate::status::Kind::Connected);
    link.apply(L::Synced(next, Ok(()), T0));
    assert!(link.connected());
    assert!(!link.in_grace());
    // The connection drops later: an ordinary loss, no grace left over.
    link.apply(L::Closed { attempt: next, intended: false, at: T0 });
    assert_eq!(crate::status::of(&link, true).kind, crate::status::Kind::NotConnected);

    // The list does not come: its wait ends the connection, and the grace.
    let mut link = serving();
    link.apply(L::Restart);
    let a = link.attempt();
    link.apply(L::Closed { attempt: a, intended: true, at: T0 });
    let next = link.attempt();
    link.apply(L::Reached(next));
    link.apply(L::Fired(Timer::Grace, T0));
    assert!(link.in_grace());
    let effects = link.apply(L::Fired(Timer::List(next), T0));
    assert_eq!(effects[0], Effect::Link(E::Disconnect));
    assert!(!link.in_grace(), "a grace past its time ends with the connection");
    assert_eq!(crate::status::of(&link, true).kind, crate::status::Kind::NotConnected);
}
