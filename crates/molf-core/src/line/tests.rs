//! The line as each client has it, by sequences of events: the window's
//! own machine, another computer over `ssh`, the phone — and every scenario
//! the review of 2026-10-12 found in the copies (D240, D244, D250).

use super::*;
use crate::retry::{QUICK, SLOW};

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

fn phone() -> Line {
    Line::new(
        Policy {
            local: false,
            can_start: false,
            install_on: None,
            quick: QUICK,
            after_loss: Duration::ZERO,
            grace: Duration::from_secs(30),
            list_wait: Some(Duration::from_secs(10)),
        },
        false,
    )
}

fn unreachable() -> Failure {
    Failure::Said("ssh: connect to host devbox port 22: No route to host".into())
}

/// The line started and its try failed `n` times in a row.
fn away(mut line: Line, n: usize) -> Line {
    line.apply(Event::Start);
    for _ in 0..n {
        let a = line.attempt();
        line.apply(Event::Failed(a, unreachable(), T0));
        line.apply(Event::Fired(Timer::Retry(a), T0));
    }
    line
}

/// Connected and listed, as a line that serves.
fn serving(mut line: Line) -> Line {
    line.apply(Event::Start);
    let a = line.attempt();
    for effect in line.apply(Event::Reached(a)) {
        if let Effect::TakeSeat(a) = effect {
            line.apply(Event::Seat(a, Seat::Taken));
        }
    }
    line.apply(Event::Listed(a, Ok(()), T0));
    assert!(line.connected());
    line
}

fn connects(effects: &[Effect]) -> Vec<Attempt> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Connect { attempt, .. } => Some(*attempt),
            _ => None,
        })
        .collect()
}

fn waits(effects: &[Effect]) -> Vec<Duration> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Schedule(Timer::Retry(_), wait) => Some(*wait),
            _ => None,
        })
        .collect()
}

/// D222: three quick tries, then once a minute; what `ssh` said and since
/// when are kept until the computer answers.
#[test]
fn an_unreachable_computer_is_tried_quickly_then_once_a_minute() {
    let mut line = far();
    assert_eq!(connects(&line.apply(Event::Start)), [1]);
    let mut paces = Vec::new();
    for _ in 0..4 {
        let a = line.attempt();
        paces.extend(waits(&line.apply(Event::Failed(a, unreachable(), T0))));
        assert_eq!(connects(&line.apply(Event::Fired(Timer::Retry(a), T0))), [a + 1]);
    }
    assert_eq!(paces, [QUICK, QUICK, SLOW, SLOW]);
    assert_eq!((line.tries(), line.away_since()), (4, Some(T0)));
    assert_eq!(line.last_said(), Some(&unreachable()));
    assert_eq!(line.state(), &LinkState::Reconnecting, "a retry does not flicker to Connecting");

    line.apply(Event::TryNow { replace: false });
    assert_eq!(line.tries(), 0, "asked for: quick tries again");
    assert_eq!(line.state(), &LinkState::Connecting);
    let a = line.attempt();
    assert_eq!(waits(&line.apply(Event::Failed(a, unreachable(), T0))), [QUICK]);
    let line = serving(line);
    assert_eq!((line.tries(), line.away_since(), line.last_said()), (0, None, None));
}

/// D240: a try given up on for a newer one still reports its end; it is not
/// the end of the try now running — no question closed, no retry on top.
#[test]
fn the_end_of_an_earlier_try_is_not_the_current_ones() {
    let mut line = away(far(), 1);
    let old = line.attempt();
    line.apply(Event::TryNow { replace: false });
    let new = line.attempt();
    assert!(new > old);
    assert_eq!(line.apply(Event::Question), [Effect::Ask, Effect::Asking(true)]);
    assert_eq!(line.apply(Event::Failed(old, Failure::Closed, T0)), [], "the killed ssh's end");
    assert_eq!(line.apply(Event::Closed { attempt: old, intended: false, at: T0 }), []);
    assert_eq!(line.state(), &LinkState::Connecting);
    assert_eq!(line.last_said(), Some(&unreachable()), "not the killed one's words");
    // Its timer, set before the person asked, is stale too.
    assert_eq!(line.apply(Event::Fired(Timer::Retry(old), T0)), []);
}

/// D213, D247: a question lives as long as its try; a no is the try's
/// answer and is read once; a question of no try is declined.
#[test]
fn a_question_goes_with_its_try() {
    let mut line = far();
    line.apply(Event::Start);
    assert_eq!(line.apply(Event::Question), [Effect::Ask, Effect::Asking(true)]);
    assert_eq!(line.apply(Event::Question), [Effect::Ask]);
    assert_eq!(line.apply(Event::Answered { no: false }), []);
    assert_eq!(line.apply(Event::Answered { no: true }), [Effect::Asking(false)]);
    let a = line.attempt();
    line.apply(Event::Failed(a, unreachable(), T0));
    assert!(matches!(line.state(), LinkState::SignInFailed(_)), "a no is a refused sign-in");
    assert_eq!(line.apply(Event::Question), [Effect::Decline], "nobody tries now");

    let mut line = far();
    line.apply(Event::Start);
    line.apply(Event::Question);
    let a = line.attempt();
    let effects = line.apply(Event::Reached(a));
    assert_eq!(effects[..2], [Effect::CloseQuestions, Effect::Asking(false)], "answered: its questions close");
}

/// D213: a refused sign-in or a no to `ssh` is not tried again; nor is a
/// computer being tried from "Add a computer" (D221).
#[test]
fn a_refused_sign_in_and_a_trial_wait_for_the_person() {
    let denied = Failure::Said("user@devbox: Permission denied (publickey).".into());
    let mut line = far();
    line.apply(Event::Start);
    assert!(waits(&line.apply(Event::Failed(1, denied.clone(), T0))).is_empty());
    assert_eq!(line.state(), &LinkState::SignInFailed(denied));

    let mut line = far_on(None, true);
    line.apply(Event::Start);
    assert!(waits(&line.apply(Event::Failed(1, unreachable(), T0))).is_empty());
    assert_eq!(line.state(), &LinkState::Failed(unreachable()));
    assert_eq!(line.tries(), 0);
}

/// This machine's daemon failing to start leaves the window nothing to
/// show but why; it is not tried again by itself.
#[test]
fn this_machines_failure_opens_the_window() {
    let mut line = here();
    line.apply(Event::Start);
    let failure = Failure::Here("no socket".into());
    assert_eq!(
        line.apply(Event::Failed(1, failure.clone(), T0)),
        [Effect::ShowWindow { list: false }, Effect::Changed]
    );
    assert_eq!(line.state(), &LinkState::Failed(failure));
}

/// C13: after "Restart the daemon" the end is not molf's, and the next
/// daemon is tried for, every second, while the old one steps aside.
#[test]
fn a_restart_tries_for_the_next_daemon() {
    let mut line = serving(here());
    line.apply(Event::Restart);
    assert_eq!(line.apply(Event::ShuttingDown), [], "not a quit");
    let a = line.attempt();
    assert_eq!(waits(&line.apply(Event::Closed { attempt: a, intended: true, at: T0 })), [AFTER]);
    for _ in 0..RESTART_TRIES {
        let a = line.attempt();
        line.apply(Event::Fired(Timer::Retry(a), T0));
        let a = line.attempt();
        assert_eq!(waits(&line.apply(Event::Failed(a, Failure::Here("busy".into()), T0))), [AFTER]);
    }
    let a = line.attempt();
    line.apply(Event::Fired(Timer::Retry(a), T0));
    let a = line.attempt();
    assert!(
        line.apply(Event::Failed(a, Failure::Here("busy".into()), T0)).contains(&Effect::ShowWindow { list: false })
    );
}

/// PR16, D105: stopped on purpose, this machine's daemon takes molf with
/// it, another computer's waits to be started, and the phone — which cannot
/// start one — keeps trying; lost, each is tried again after its own delay.
#[test]
fn a_closed_line_quits_waits_or_tries_again() {
    let mut line = serving(here());
    assert_eq!(line.apply(Event::ShuttingDown), [Effect::Quit]);
    assert_eq!(line.apply(Event::Closed { attempt: 1, intended: true, at: T0 }), [Effect::Quit]);

    let mut line = serving(far());
    assert_eq!(line.apply(Event::ShuttingDown), []);
    line.apply(Event::Closed { attempt: 1, intended: true, at: T0 });
    assert_eq!(line.state(), &LinkState::Stopped);
    assert_eq!(connects(&line.apply(Event::TryNow { replace: false })), [2], "Start");

    let mut line = serving(phone());
    assert_eq!(connects(&line.apply(Event::Closed { attempt: 1, intended: true, at: T0 })), [2]);
    assert_eq!(line.state(), &LinkState::Connecting);

    let mut line = serving(here());
    assert_eq!(waits(&line.apply(Event::Closed { attempt: 1, intended: false, at: T0 })), [AFTER]);
    let mut line = serving(far());
    assert_eq!(waits(&line.apply(Event::Closed { attempt: 1, intended: false, at: T0 })), [QUICK]);
    assert_eq!(line.state(), &LinkState::Reconnecting);
    assert_eq!(line.away_since(), Some(T0));
}

/// The seat (A4): asked for before the list; another process holding it
/// hands this start over, or — once the windows are shown — is said; the
/// line going down before the answer is logged once, and its close retries.
#[test]
fn the_seat_comes_before_the_list() {
    let mut line = here();
    line.apply(Event::Start);
    assert_eq!(line.apply(Event::Reached(1)), [Effect::TakeSeat(1)]);
    assert_eq!(line.apply(Event::Seat(1, Seat::Taken)), [Effect::Subscribe(1)]);

    let mut line = here();
    line.apply(Event::Start);
    line.apply(Event::Reached(1));
    assert_eq!(line.apply(Event::Seat(1, Seat::HeldElsewhere { restored: false })), [Effect::HandOver]);

    let mut line = here();
    line.apply(Event::Start);
    line.apply(Event::Reached(1));
    line.apply(Event::Seat(1, Seat::HeldElsewhere { restored: true }));
    assert_eq!(line.state(), &LinkState::SeatTaken);

    let mut line = here();
    line.apply(Event::Start);
    line.apply(Event::Reached(1));
    assert_eq!(line.apply(Event::Seat(1, Seat::LineDown)), [Effect::SeatLost]);
    line.apply(Event::Closed { attempt: 1, intended: false, at: T0 });
    line.apply(Event::Fired(Timer::Retry(1), T0));
    line.apply(Event::Reached(2));
    assert_eq!(line.apply(Event::Seat(2, Seat::LineDown)), [], "said once");
    assert_eq!(line.state(), &LinkState::Reconnecting);
}

/// A window another `molf` asked for before the list is opened after it.
#[test]
fn a_window_asked_for_before_the_list_is_opened_after_it() {
    let mut line = here();
    line.apply(Event::Start);
    line.apply(Event::Reached(1));
    let ask = OpenRequest { request_id: "r".into(), cwd: None };
    assert_eq!(line.apply(Event::OpenAsked(ask.clone())), []);
    line.apply(Event::Seat(1, Seat::Taken));
    let effects = line.apply(Event::Listed(1, Ok(()), T0));
    assert!(effects.contains(&Effect::OpenWindow(ask.clone())));
    assert_eq!(line.apply(Event::OpenAsked(ask.clone())), [Effect::OpenWindow(ask)]);
}

/// A list that does not come: said, and the window opens to say it.
#[test]
fn no_list_is_said() {
    let mut line = here();
    line.apply(Event::Start);
    line.apply(Event::Reached(1));
    line.apply(Event::Seat(1, Seat::Taken));
    let effects = line.apply(Event::Listed(1, Err(None), T0));
    assert!(effects.contains(&Effect::ShowWindow { list: false }));
    assert_eq!(line.state(), &LinkState::NoSessionList(None));
    // An answer of a connection that is over is no news.
    line.apply(Event::Closed { attempt: 1, intended: false, at: T0 });
    assert_eq!(line.apply(Event::Listed(1, Err(None), T0)), []);
    assert_eq!(line.state(), &LinkState::Reconnecting);
}

/// D212, D245: a missing server that this machine's runs as is put there
/// once a run; a copy that fails says why, and Try again copies again.
#[test]
fn a_missing_server_is_put_there_once() {
    let missing = Refusal::ServerMissing { build: "b".into(), platform: "Linux x86_64".into(), path: "/p".into() };
    let mut line = far_on(Some("Linux x86_64"), false);
    line.apply(Event::Start);
    assert_eq!(line.apply(Event::Refused(1, missing.clone()))[0], Effect::Install("/p".into()));
    line.apply(Event::Installing { sent: 50, size: 100 });
    assert_eq!(line.state(), &LinkState::Installing { done: 50, missing: missing.clone() });
    line.apply(Event::Installed(Err(Failure::NoAnswer)));
    assert_eq!(line.state(), &LinkState::InstallFailed { failure: Failure::NoAnswer, missing: missing.clone() });
    line.apply(Event::TryNow { replace: false });
    let a = line.attempt();
    assert_eq!(line.apply(Event::Refused(a, missing.clone()))[0], Effect::Install("/p".into()), "again");
    assert_eq!(connects(&line.apply(Event::Installed(Ok(())))), [a + 1]);
    let a = line.attempt();
    line.apply(Event::Refused(a, missing.clone()));
    assert_eq!(line.state(), &LinkState::Refused(missing), "put there once; it did not serve");

    let mut line = far_on(Some("Darwin arm64"), false);
    line.apply(Event::Start);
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
    line.apply(Event::Start);
    let effects = line.apply(Event::Refused(1, other(Some(0))));
    assert!(effects.contains(&Effect::Connect { attempt: 2, replace: true }));
    let effects = line.apply(Event::Refused(2, other(Some(0))));
    assert!(effects.contains(&Effect::ShowWindow { list: true }), "asked, the second time");
    assert!(matches!(line.state(), LinkState::Refused(_)));
    line.apply(Event::TryNow { replace: true });
    assert_eq!(connects(&[]), Vec::<Attempt>::new());
}

/// D221, D218: the name given in "Add a computer" goes to the daemon once
/// one there answers.
#[test]
fn a_name_waits_for_a_daemon() {
    let mut line = far_on(None, true);
    line.apply(Event::Start);
    line.apply(Event::Adopted { name: Some("box".into()) });
    assert!(!line.trial());
    let effects = line.apply(Event::Reached(1));
    assert_eq!(effects, [Effect::GiveName("box".into()), Effect::Subscribe(1)]);
    let mut line = serving(far());
    assert_eq!(line.apply(Event::Adopted { name: Some("box".into()) }), [Effect::GiveName("box".into())]);
}

/// The phone (D238, MB7): a lost line is made again at once; out of reach,
/// the window's pace; the network changing starts the quick tries over.
#[test]
fn the_phone_reconnects_at_once_and_on_a_new_network() {
    let mut line = serving(phone());
    assert_eq!(
        line.apply(Event::Closed { attempt: 1, intended: false, at: T0 }),
        [Effect::Connect { attempt: 2, replace: false }, Effect::Changed]
    );
    assert_eq!(waits(&line.apply(Event::Failed(2, Failure::Unreachable("no route".into()), T0))), [QUICK]);
    assert_eq!(line.state(), &LinkState::Reconnecting);
    assert_eq!(connects(&line.apply(Event::NetworkChanged)), [3]);
    assert_eq!(line.tries(), 0);

    let mut line = serving(phone());
    let effects = line.apply(Event::NetworkChanged);
    assert_eq!(effects[0], Effect::Disconnect, "a socket that may only look open");
    assert_eq!(connects(&effects), [3]);
    assert_eq!(line.apply(Event::Closed { attempt: 1, intended: false, at: T0 }), [], "its close is stale");
}

/// D250: a tap on "Can't reach" is Try again; a daemon that does not let
/// the phone in is not knocked on again.
#[test]
fn the_phone_tries_on_a_tap_and_knows_a_refusal() {
    let mut line = away(phone(), 3);
    assert_eq!(line.tries(), 3);
    assert_eq!(connects(&line.apply(Event::TryNow { replace: false })), [5]);
    assert_eq!(line.tries(), 0);
    let effects = line.apply(Event::Failed(5, Failure::NotLetIn("revoked".into()), T0));
    assert!(waits(&effects).is_empty(), "no more tries");
    assert!(matches!(line.state(), LinkState::SignInFailed(Failure::NotLetIn(_))));
}

/// MB7, D126: in the background the connection is kept for the grace, then
/// let go; a lost line stays lost until the return, which pings a kept one
/// and makes a let-go one again.
#[test]
fn the_phone_in_the_background() {
    let mut line = serving(phone());
    assert_eq!(
        line.apply(Event::Backgrounded),
        [Effect::Detach, Effect::Schedule(Timer::Grace(1), Duration::from_secs(30))]
    );
    assert_eq!(line.apply(Event::Foreground), [Effect::Ping(1)], "back within the grace");
    assert_eq!(line.apply(Event::Fired(Timer::Grace(1), T0)), [], "that trip is over");
    assert_eq!(line.apply(Event::Pinged(1, true)), [Effect::Resume { whole: false }]);

    line.apply(Event::Backgrounded);
    let effects = line.apply(Event::Fired(Timer::Grace(3), T0));
    assert_eq!(effects[0], Effect::Disconnect);
    assert_eq!(line.state(), &LinkState::Paused);
    assert_eq!(connects(&line.apply(Event::Foreground)), [3]);

    // A ping on the return that goes unanswered: made again.
    let mut line = serving(phone());
    line.apply(Event::Backgrounded);
    line.apply(Event::Foreground);
    let effects = line.apply(Event::Pinged(1, false));
    assert_eq!(effects[0], Effect::Disconnect);
    assert_eq!(connects(&effects), [3]);

    // Lost out of sight: not made again until the return.
    let mut line = serving(phone());
    line.apply(Event::Backgrounded);
    assert_eq!(line.apply(Event::Closed { attempt: 1, intended: false, at: T0 }), [Effect::Changed]);
    assert_eq!(line.state(), &LinkState::Paused);
    assert_eq!(connects(&line.apply(Event::Foreground)), [2]);
}

/// A try that comes through while the phone is out of sight is let go after
/// the grace like any other.
#[test]
fn a_line_made_in_the_background_has_its_grace() {
    let mut line = phone();
    line.apply(Event::Start);
    line.apply(Event::Backgrounded);
    let effects = line.apply(Event::Reached(1));
    assert!(effects.contains(&Effect::Schedule(Timer::Grace(1), Duration::from_secs(30))));
}

/// A line that comes up out of sight sends no screens; the return's ping
/// attaches every showing, since none was attached on it.
#[test]
fn a_line_made_in_the_background_waits_for_the_return_to_show() {
    let mut line = phone();
    line.apply(Event::Start);
    line.apply(Event::Backgrounded);
    line.apply(Event::Reached(1));
    let effects = line.apply(Event::Listed(1, Ok(()), T0));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Resume { .. })), "{effects:?}");
    assert_eq!(line.apply(Event::Foreground), [Effect::Ping(1)]);
    assert_eq!(line.apply(Event::Pinged(1, true)), [Effect::Resume { whole: true }]);
    line.apply(Event::Backgrounded);
    line.apply(Event::Foreground);
    assert_eq!(line.apply(Event::Pinged(1, true)), [Effect::Resume { whole: false }], "owed once");
}

/// Whatever comes after the client said it is going is nothing.
#[test]
fn a_leaving_client_tries_nothing() {
    let mut line = serving(far());
    line.apply(Event::Leaving);
    assert_eq!(line.apply(Event::Closed { attempt: 1, intended: false, at: T0 }), []);
}

/// Only `ssh`'s own words, or a refused handshake, say it did not let molf
/// in.
#[test]
fn only_ssh_or_the_handshake_refuse_a_sign_in() {
    assert!(Failure::Said("Host key verification failed.".into()).refused_sign_in());
    assert!(Failure::NotLetIn("x".into()).refused_sign_in());
    assert!(!Failure::NoSsh("Permission denied".into()).refused_sign_in());
}

/// The review of 2026-10-12, on the phone: a list that fails, or never
/// comes over a socket that only looks open, is a broken line — let go and
/// tried again at the pace of a computer out of reach, not left serving
/// nothing.
#[test]
fn a_line_without_its_list_is_made_again() {
    let mut line = phone();
    line.apply(Event::Start);
    let effects = line.apply(Event::Reached(1));
    assert_eq!(effects[..2], [Effect::Subscribe(1), Effect::Schedule(Timer::List(1), Duration::from_secs(10))]);
    let effects = line.apply(Event::Fired(Timer::List(1), T0));
    assert_eq!(effects[0], Effect::Disconnect);
    assert_eq!(waits(&effects), [QUICK]);
    assert_eq!(line.state(), &LinkState::Reconnecting);
    let a = line.attempt();
    assert_eq!(connects(&line.apply(Event::Fired(Timer::Retry(a), T0))), [a + 1]);

    let mut line = serving(phone());
    assert_eq!(line.apply(Event::Fired(Timer::List(1), T0)), [], "listed in time");
    let mut line = phone();
    line.apply(Event::Start);
    line.apply(Event::Reached(1));
    let effects = line.apply(Event::Listed(1, Err(None), T0));
    assert_eq!(effects[0], Effect::Disconnect);
    assert_eq!(waits(&effects), [QUICK]);

    // The window waits as long as the connection lives, and says a refusal.
    let mut line = far();
    line.apply(Event::Start);
    line.apply(Event::Reached(1));
    line.apply(Event::Listed(1, Err(None), T0));
    assert_eq!(line.state(), &LinkState::NoSessionList(None));
}
