//! The window's line by sequences of events: the window's own machine and
//! another computer over `ssh` — and every scenario the review of
//! 2026-10-12 found in the copies (D240, D244).

use std::time::Duration;

use super::*;
use crate::{
    line::{Effect as E, Event as L, RESTART_TRIES, Timer},
    retry::{QUICK, SLOW},
};

const T0: SystemTime = SystemTime::UNIX_EPOCH;
const AFTER: Duration = Duration::from_secs(1);

fn here() -> Line {
    Line::new(
        Policy {
            local: true,
            can_start: false,
            install_on: None,
            quick: AFTER,
            after_loss: AFTER,
            grace: Duration::ZERO,
            list_wait: None,
        },
        false,
    )
}

fn far() -> Line {
    far_on(None, false)
}

fn far_on(platform: Option<&str>, trial: bool) -> Line {
    Line::new(
        Policy {
            local: false,
            can_start: true,
            install_on: platform.map(str::to_string),
            quick: QUICK,
            after_loss: QUICK,
            grace: Duration::ZERO,
            list_wait: None,
        },
        trial,
    )
}

fn unreachable() -> Failure {
    Failure::Said("ssh: connect to host devbox port 22: No route to host".into())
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
fn serving(mut line: Line) -> Line {
    line.apply(L::Start);
    let a = line.attempt();
    for effect in line.apply(L::Reached(a)) {
        if let Effect::TakeSeat(a) = effect {
            line.apply(Event::Seat(a, Seat::Taken));
        }
    }
    line.apply(L::Listed(a, Ok(()), T0));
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

/// D222: three quick tries, then once a minute; what `ssh` said and since
/// when are kept until the computer answers.
#[test]
fn an_unreachable_computer_is_tried_quickly_then_once_a_minute() {
    let mut line = far();
    assert_eq!(connects(&line.apply(L::Start)), [1]);
    let mut paces = Vec::new();
    for _ in 0..4 {
        let a = line.attempt();
        paces.extend(waits(&line.apply(L::Failed(a, unreachable(), T0))));
        assert_eq!(connects(&line.apply(L::Fired(Timer::Retry(a), T0))), [a + 1]);
    }
    assert_eq!(paces, [QUICK, QUICK, SLOW, SLOW]);
    assert_eq!((line.tries(), line.away_since()), (4, Some(T0)));
    assert_eq!(line.last_said(), Some(&unreachable()));
    assert_eq!(line.state(), &LinkState::Reconnecting, "a retry does not flicker to Connecting");

    line.apply(L::TryNow { replace: false });
    assert_eq!(line.tries(), 0, "asked for: quick tries again");
    assert_eq!(line.state(), &LinkState::Connecting);
    let a = line.attempt();
    assert_eq!(waits(&line.apply(L::Failed(a, unreachable(), T0))), [QUICK]);
    let line = serving(line);
    assert_eq!((line.tries(), line.away_since(), line.last_said()), (0, None, None));
}

/// D240: a try given up on for a newer one still reports its end; it is not
/// the end of the try now running — no question closed, no retry on top.
#[test]
fn the_end_of_an_earlier_try_is_not_the_current_ones() {
    let mut line = away(far(), 1);
    let old = line.attempt();
    line.apply(L::TryNow { replace: false });
    let new = line.attempt();
    assert!(new > old);
    assert_eq!(line.apply(Event::Question), [Effect::Ask, Effect::Asking(true)]);
    assert_eq!(line.apply(L::Failed(old, Failure::Closed, T0)), [], "the killed ssh's end");
    assert_eq!(line.apply(L::Closed { attempt: old, intended: false, at: T0 }), []);
    assert_eq!(line.state(), &LinkState::Connecting);
    assert_eq!(line.last_said(), Some(&unreachable()), "not the killed one's words");
    // Its timer, set before the person asked, is stale too.
    assert_eq!(line.apply(L::Fired(Timer::Retry(old), T0)), []);
}

/// D213, D247: a question lives as long as its try; a no is the try's
/// answer and is read once; a question of no try is declined; a new try
/// closes the questions of the one it replaces, before it starts.
#[test]
fn a_question_goes_with_its_try() {
    let mut line = far();
    line.apply(L::Start);
    assert_eq!(line.apply(Event::Question), [Effect::Ask, Effect::Asking(true)]);
    assert_eq!(line.apply(Event::Question), [Effect::Ask]);
    assert_eq!(line.apply(Event::Answered { no: false }), []);
    assert_eq!(line.apply(Event::Answered { no: true }), [Effect::Asking(false)]);
    let a = line.attempt();
    line.apply(L::Failed(a, unreachable(), T0));
    assert!(matches!(line.state(), LinkState::SignInFailed(_)), "a no is a refused sign-in");
    assert_eq!(line.apply(Event::Question), [Effect::Decline], "nobody tries now");

    let mut line = far();
    line.apply(L::Start);
    line.apply(Event::Question);
    let a = line.attempt();
    let effects = line.apply(L::Reached(a));
    assert_eq!(effects[..2], [Effect::CloseQuestions, Effect::Asking(false)], "answered: its questions close");

    let mut line = far();
    line.apply(L::Start);
    line.apply(Event::Question);
    line.apply(Event::Answered { no: true });
    line.apply(Event::Question);
    assert_eq!(
        line.apply(L::TryNow { replace: false })[..3],
        [Effect::CloseQuestions, Effect::Asking(false), Effect::Line(E::Connect { attempt: 2, replace: false })]
    );
    let effects = line.apply(L::Failed(2, unreachable(), T0));
    assert_eq!(waits(&effects), [QUICK], "the no was the replaced try's");
}

/// D213: a refused sign-in or a no to `ssh` is not tried again; nor is a
/// computer being tried from "Add a computer" (D221).
#[test]
fn a_refused_sign_in_and_a_trial_wait_for_the_person() {
    let denied = Failure::Said("user@devbox: Permission denied (publickey).".into());
    let mut line = far();
    line.apply(L::Start);
    assert!(waits(&line.apply(L::Failed(1, denied.clone(), T0))).is_empty());
    assert_eq!(line.state(), &LinkState::SignInFailed(denied));

    let mut line = far_on(None, true);
    line.apply(L::Start);
    assert!(waits(&line.apply(L::Failed(1, unreachable(), T0))).is_empty());
    assert_eq!(line.state(), &LinkState::Failed(unreachable()));
    assert_eq!(line.tries(), 0);
}

/// This machine's daemon failing to start leaves the window nothing to
/// show but why; it is not tried again by itself.
#[test]
fn this_machines_failure_opens_the_window() {
    let mut line = here();
    line.apply(L::Start);
    let failure = Failure::Here("no socket".into());
    assert_eq!(line.apply(L::Failed(1, failure.clone(), T0)), [Effect::ShowWindow { list: false }, changed()]);
    assert_eq!(line.state(), &LinkState::Failed(failure));
}

/// C13: after "Restart the daemon" the end is not molf's, and the next
/// daemon is tried for, every second, while the old one steps aside.
#[test]
fn a_restart_tries_for_the_next_daemon() {
    let mut line = serving(here());
    line.apply(L::Restart);
    assert_eq!(line.apply(Event::ShuttingDown), [], "not a quit");
    let a = line.attempt();
    assert_eq!(waits(&line.apply(L::Closed { attempt: a, intended: true, at: T0 })), [AFTER]);
    for _ in 0..RESTART_TRIES {
        let a = line.attempt();
        line.apply(L::Fired(Timer::Retry(a), T0));
        let a = line.attempt();
        assert_eq!(waits(&line.apply(L::Failed(a, Failure::Here("busy".into()), T0))), [AFTER]);
    }
    let a = line.attempt();
    line.apply(L::Fired(Timer::Retry(a), T0));
    let a = line.attempt();
    assert!(line.apply(L::Failed(a, Failure::Here("busy".into()), T0)).contains(&Effect::ShowWindow { list: false }));
}

/// PR16, D105: stopped on purpose, this machine's daemon takes molf with
/// it and another computer's waits to be started; lost, each is tried
/// again after its own delay.
#[test]
fn a_closed_line_quits_or_waits_or_tries_again() {
    let mut line = serving(here());
    assert_eq!(line.apply(Event::ShuttingDown), [Effect::Quit]);
    assert_eq!(line.apply(L::Closed { attempt: 1, intended: true, at: T0 }), [Effect::Quit]);

    let mut line = serving(far());
    assert_eq!(line.apply(Event::ShuttingDown), []);
    line.apply(L::Closed { attempt: 1, intended: true, at: T0 });
    assert_eq!(line.state(), &LinkState::Stopped);
    assert_eq!(connects(&line.apply(L::TryNow { replace: false })), [2], "Start");

    let mut line = serving(here());
    assert_eq!(waits(&line.apply(L::Closed { attempt: 1, intended: false, at: T0 })), [AFTER]);
    let mut line = serving(far());
    assert_eq!(waits(&line.apply(L::Closed { attempt: 1, intended: false, at: T0 })), [QUICK]);
    assert_eq!(line.state(), &LinkState::Reconnecting);
    assert_eq!(line.away_since(), Some(T0));
}

/// The seat (A4): asked for before the list; another process holding it
/// hands this start over, or — once the windows are shown — is said; the
/// line going down before the answer is logged once, and its close retries.
#[test]
fn the_seat_comes_before_the_list() {
    let mut line = here();
    line.apply(L::Start);
    assert_eq!(line.apply(L::Reached(1)), [Effect::TakeSeat(1)]);
    assert_eq!(line.apply(Event::Seat(1, Seat::Taken)), [Effect::Line(E::Subscribe(1))]);

    let mut line = here();
    line.apply(L::Start);
    line.apply(L::Reached(1));
    assert_eq!(line.apply(Event::Seat(1, Seat::HeldElsewhere { restored: false })), [Effect::HandOver]);

    let mut line = here();
    line.apply(L::Start);
    line.apply(L::Reached(1));
    line.apply(Event::Seat(1, Seat::HeldElsewhere { restored: true }));
    assert_eq!(line.state(), &LinkState::SeatTaken);

    let mut line = here();
    line.apply(L::Start);
    line.apply(L::Reached(1));
    assert_eq!(line.apply(Event::Seat(1, Seat::LineDown)), [Effect::SeatLost]);
    line.apply(L::Closed { attempt: 1, intended: false, at: T0 });
    line.apply(L::Fired(Timer::Retry(1), T0));
    line.apply(L::Reached(2));
    assert_eq!(line.apply(Event::Seat(2, Seat::LineDown)), [], "said once");
    assert_eq!(line.state(), &LinkState::Reconnecting);
}

/// Only this machine's line holds the seat: another computer's goes
/// straight to its list, and neither its daemon stopping nor a window
/// asked for is anything to it.
#[test]
fn another_computer_holds_no_seat() {
    let mut line = far();
    line.apply(L::Start);
    assert_eq!(line.apply(L::Reached(1)), [Effect::Line(E::Subscribe(1))]);
    let ask = OpenRequest { request_id: "r".into(), cwd: None };
    assert_eq!(line.apply(Event::OpenAsked(ask)), []);
    line.apply(L::Listed(1, Ok(()), T0));
    assert_eq!(line.apply(Event::ShuttingDown), []);
}

/// A window another `molf` asked for before the list is opened after it.
#[test]
fn a_window_asked_for_before_the_list_is_opened_after_it() {
    let mut line = here();
    line.apply(L::Start);
    line.apply(L::Reached(1));
    let ask = OpenRequest { request_id: "r".into(), cwd: None };
    assert_eq!(line.apply(Event::OpenAsked(ask.clone())), []);
    line.apply(Event::Seat(1, Seat::Taken));
    let effects = line.apply(L::Listed(1, Ok(()), T0));
    assert!(effects.contains(&Effect::OpenWindow(ask.clone())));
    assert_eq!(line.apply(Event::OpenAsked(ask.clone())), [Effect::OpenWindow(ask)]);
}

/// A list that does not come: said, and the window opens to say it.
#[test]
fn no_list_is_said() {
    let mut line = here();
    line.apply(L::Start);
    line.apply(L::Reached(1));
    line.apply(Event::Seat(1, Seat::Taken));
    let effects = line.apply(L::Listed(1, Err(None), T0));
    assert!(effects.contains(&Effect::ShowWindow { list: false }));
    assert_eq!(line.state(), &LinkState::NoSessionList(None));
    // An answer of a connection that is over is no news.
    line.apply(L::Closed { attempt: 1, intended: false, at: T0 });
    assert_eq!(line.apply(L::Listed(1, Err(None), T0)), []);
    assert_eq!(line.state(), &LinkState::Reconnecting);

    // Another computer's waits as long as the connection lives, and says a
    // refusal where its rows are.
    let mut line = far();
    line.apply(L::Start);
    line.apply(L::Reached(1));
    assert_eq!(line.apply(L::Listed(1, Err(None), T0)), [changed()]);
    assert_eq!(line.state(), &LinkState::NoSessionList(None));
}

/// D212, D245: a missing server that this machine's runs as is put there
/// once a run; a copy that fails says why, and Try again copies again.
#[test]
fn a_missing_server_is_put_there_once() {
    let missing = Refusal::ServerMissing { build: "b".into(), platform: "Linux x86_64".into(), path: "/p".into() };
    let mut line = far_on(Some("Linux x86_64"), false);
    line.apply(L::Start);
    assert_eq!(line.apply(Event::Refused(1, missing.clone()))[0], Effect::Install("/p".into()));
    line.apply(Event::Installing { sent: 50, size: 100 });
    assert_eq!(line.state(), &LinkState::Installing { done: 50, missing: missing.clone() });
    line.apply(Event::Installed(Err(Failure::NoAnswer)));
    assert_eq!(line.state(), &LinkState::InstallFailed { failure: Failure::NoAnswer, missing: missing.clone() });
    line.apply(L::TryNow { replace: false });
    let a = line.attempt();
    assert_eq!(line.apply(Event::Refused(a, missing.clone()))[0], Effect::Install("/p".into()), "again");
    assert_eq!(connects(&line.apply(Event::Installed(Ok(())))), [a + 1]);
    let a = line.attempt();
    line.apply(Event::Refused(a, missing.clone()));
    assert_eq!(line.state(), &LinkState::Refused(missing), "put there once; it did not serve");

    let mut line = far_on(Some("Darwin arm64"), false);
    line.apply(L::Start);
    line.apply(Event::Refused(
        1,
        Refusal::ServerMissing { build: "b".into(), platform: "Linux x86_64".into(), path: "/p".into() },
    ));
    assert!(matches!(line.state(), LinkState::Refused(_)), "this machine's does not run there");
}

/// D223: an empty daemon of another build is replaced without a question,
/// once, before the line first reached a daemon.
#[test]
fn an_empty_daemon_of_another_build_is_replaced_once() {
    let other = |sessions| Refusal::OtherBuild { daemon: "a".into(), this: "b".into(), sessions };
    let mut line = here();
    line.apply(L::Start);
    let effects = line.apply(Event::Refused(1, other(Some(0))));
    assert!(effects.contains(&Effect::Line(E::Connect { attempt: 2, replace: true })));
    let effects = line.apply(Event::Refused(2, other(Some(0))));
    assert!(effects.contains(&Effect::ShowWindow { list: true }), "asked, the second time");
    assert!(matches!(line.state(), LinkState::Refused(_)));
    let effects = line.apply(L::TryNow { replace: true });
    assert!(effects.contains(&Effect::Line(E::Connect { attempt: 3, replace: true })), "on the person's word");
}

/// D221, D218: the name given in "Add a computer" goes to the daemon once
/// one there answers.
#[test]
fn a_name_waits_for_a_daemon() {
    let mut line = far_on(None, true);
    line.apply(L::Start);
    line.apply(Event::Adopted { name: Some("box".into()) });
    assert!(!line.trial());
    let effects = line.apply(L::Reached(1));
    assert_eq!(effects, [Effect::GiveName("box".into()), Effect::Line(E::Subscribe(1))]);
    let mut line = serving(far());
    assert_eq!(line.apply(Event::Adopted { name: Some("box".into()) }), [Effect::GiveName("box".into())]);
}

/// Whatever comes after the client said it is going is nothing.
#[test]
fn a_leaving_client_tries_nothing() {
    let mut line = serving(far());
    line.apply(L::Leaving);
    assert_eq!(line.apply(L::Closed { attempt: 1, intended: false, at: T0 }), []);
}

/// Only `ssh`'s own words, or a refused handshake, say it did not let molf
/// in.
#[test]
fn only_ssh_or_the_handshake_refuse_a_sign_in() {
    assert!(Failure::Said("Host key verification failed.".into()).refused_sign_in());
    assert!(Failure::NotLetIn("x".into()).refused_sign_in());
    assert!(!Failure::NoSsh("Permission denied".into()).refused_sign_in());
}
