//! The phone's line by sequences of events: a line lost and made again, a
//! new network, the trips to the background — and the scenarios of the
//! review of 2026-10-12 (D238, D250).

use std::time::Duration;

use super::*;
use crate::{
    line::{Event as L, Effect as E, Failure, Timer},
    retry::QUICK,
};

const T0: SystemTime = SystemTime::UNIX_EPOCH;
const GRACE: Duration = Duration::from_secs(30);

fn phone() -> Line {
    Line::new(Policy {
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
    Effect::Line(E::Changed)
}

/// The line started and its try failed `n` times in a row.
fn away(mut line: Line, n: usize) -> Line {
    line.apply(L::Start);
    for _ in 0..n {
        let a = line.attempt();
        line.apply(L::Failed(a, unreachable(), T0));
        line.apply(L::Fired(Timer::Retry(a), T0));
    }
    line
}

/// Connected and listed, as a line that serves.
fn serving() -> Line {
    let mut line = phone();
    line.apply(L::Start);
    line.apply(L::Reached(1));
    line.apply(L::Listed(1, Ok(()), T0));
    assert!(line.connected());
    line
}

fn connects(effects: &[Effect]) -> Vec<Attempt> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Line(E::Connect { attempt, .. }) => Some(*attempt),
            _ => None,
        })
        .collect()
}

fn waits(effects: &[Effect]) -> Vec<Duration> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Line(E::Schedule(Timer::Retry(_), wait)) => Some(*wait),
            _ => None,
        })
        .collect()
}

/// The phone (D238, MB7): a lost line is made again at once; out of reach,
/// the window's pace; the network changing starts the quick tries over. A
/// daemon stopped on purpose cannot be started from here, and is tried for.
#[test]
fn the_phone_reconnects_at_once_and_on_a_new_network() {
    let mut line = serving();
    assert_eq!(
        line.apply(L::Closed { attempt: 1, intended: false, at: T0 }),
        [Effect::Line(E::Connect { attempt: 2, replace: false }), changed()]
    );
    assert_eq!(waits(&line.apply(L::Failed(2, unreachable(), T0))), [QUICK]);
    assert_eq!(line.state(), &LinkState::Reconnecting);
    assert_eq!(connects(&line.apply(Event::NetworkChanged)), [3]);
    assert_eq!(line.tries(), 0);

    let mut line = serving();
    let effects = line.apply(Event::NetworkChanged);
    assert_eq!(effects[0], Effect::Line(E::Disconnect), "a socket that may only look open");
    assert_eq!(connects(&effects), [3]);
    assert_eq!(line.apply(L::Closed { attempt: 1, intended: false, at: T0 }), [], "its close is stale");

    let mut line = serving();
    assert_eq!(connects(&line.apply(L::Closed { attempt: 1, intended: true, at: T0 })), [2]);
    assert_eq!(line.state(), &LinkState::Connecting);
}

/// D250: a tap on "Can't reach" is Try again; a daemon that does not let
/// the phone in is not knocked on again.
#[test]
fn the_phone_tries_on_a_tap_and_knows_a_refusal() {
    let mut line = away(phone(), 3);
    assert_eq!(line.tries(), 3);
    assert_eq!(connects(&line.apply(L::TryNow { replace: false })), [5]);
    assert_eq!(line.tries(), 0);
    let effects = line.apply(L::Failed(5, Failure::NotLetIn("revoked".into()), T0));
    assert!(waits(&effects).is_empty(), "no more tries");
    assert!(matches!(line.state(), LinkState::SignInFailed(Failure::NotLetIn(_))));
}

/// MB7, D126: in the background the connection is kept for the grace, then
/// let go; a lost line stays lost until the return, which pings a kept one
/// and makes a let-go one again.
#[test]
fn the_phone_in_the_background() {
    let mut line = serving();
    assert_eq!(line.apply(Event::Backgrounded), [Effect::Detach, Effect::Grace(1, GRACE)]);
    assert_eq!(line.apply(Event::Foreground), [Effect::Ping(1)], "back within the grace");
    assert_eq!(line.apply(Event::GraceOver(1)), [], "that trip is over");
    assert_eq!(line.apply(Event::Pinged(1, true)), [Effect::Resume { whole: false }]);

    line.apply(Event::Backgrounded);
    let effects = line.apply(Event::GraceOver(3));
    assert_eq!(effects[0], Effect::Line(E::Disconnect));
    assert_eq!(line.state(), &LinkState::Paused);
    assert_eq!(connects(&line.apply(Event::Foreground)), [3]);

    // A ping on the return that goes unanswered: made again.
    let mut line = serving();
    line.apply(Event::Backgrounded);
    line.apply(Event::Foreground);
    let effects = line.apply(Event::Pinged(1, false));
    assert_eq!(effects[0], Effect::Line(E::Disconnect));
    assert_eq!(connects(&effects), [3]);

    // Lost out of sight: not made again until the return.
    let mut line = serving();
    line.apply(Event::Backgrounded);
    assert_eq!(line.apply(L::Closed { attempt: 1, intended: false, at: T0 }), [changed()]);
    assert_eq!(line.state(), &LinkState::Paused);
    assert_eq!(connects(&line.apply(Event::Foreground)), [2]);
}

/// A try that comes through while the phone is out of sight is let go after
/// the grace like any other.
#[test]
fn a_line_made_in_the_background_has_its_grace() {
    let mut line = phone();
    line.apply(L::Start);
    line.apply(Event::Backgrounded);
    let effects = line.apply(L::Reached(1));
    assert!(effects.contains(&Effect::Grace(1, GRACE)));
}

/// A line that comes up out of sight sends no screens; the return's ping
/// attaches every showing, since none was attached on it — once, and not
/// on a connection that replaced it.
#[test]
fn a_line_made_in_the_background_waits_for_the_return_to_show() {
    let mut line = phone();
    line.apply(L::Start);
    line.apply(Event::Backgrounded);
    line.apply(L::Reached(1));
    let effects = line.apply(L::Listed(1, Ok(()), T0));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Resume { .. })), "{effects:?}");
    assert_eq!(line.apply(Event::Foreground), [Effect::Ping(1)]);
    assert_eq!(line.apply(Event::Pinged(1, true)), [Effect::Resume { whole: true }]);
    line.apply(Event::Backgrounded);
    line.apply(Event::Foreground);
    assert_eq!(line.apply(Event::Pinged(1, true)), [Effect::Resume { whole: false }], "owed once");

    let mut line = phone();
    line.apply(L::Start);
    line.apply(Event::Backgrounded);
    line.apply(L::Reached(1));
    line.apply(L::Listed(1, Ok(()), T0));
    line.apply(Event::NetworkChanged);
    line.apply(Event::Foreground);
    let a = line.attempt();
    line.apply(L::Reached(a));
    assert!(line.apply(L::Listed(a, Ok(()), T0)).contains(&Effect::Resume { whole: true }), "a new connection");
}

/// The review of 2026-10-12, on the phone: a list that fails, or never
/// comes over a socket that only looks open, is a broken line — let go and
/// tried again at the pace of a computer out of reach, not left serving
/// nothing.
#[test]
fn a_line_without_its_list_is_made_again() {
    let mut line = phone();
    line.apply(L::Start);
    let effects = line.apply(L::Reached(1));
    assert_eq!(
        effects[..2],
        [Effect::Line(E::Subscribe(1)), Effect::Line(E::Schedule(Timer::List(1), Duration::from_secs(10)))]
    );
    let effects = line.apply(L::Fired(Timer::List(1), T0));
    assert_eq!(effects[0], Effect::Line(E::Disconnect));
    assert_eq!(waits(&effects), [QUICK]);
    assert_eq!(line.state(), &LinkState::Reconnecting);
    let a = line.attempt();
    assert_eq!(connects(&line.apply(L::Fired(Timer::Retry(a), T0))), [a + 1]);

    let mut line = serving();
    assert_eq!(line.apply(L::Fired(Timer::List(1), T0)), [], "listed in time");
    let mut line = phone();
    line.apply(L::Start);
    line.apply(L::Reached(1));
    let effects = line.apply(L::Listed(1, Err(None), T0));
    assert_eq!(effects[0], Effect::Line(E::Disconnect));
    assert_eq!(waits(&effects), [QUICK]);
}

/// Whatever comes after the client said it is going is nothing.
#[test]
fn a_leaving_client_tries_nothing() {
    let mut line = serving();
    line.apply(L::Leaving);
    assert_eq!(line.apply(Event::Foreground), []);
}
