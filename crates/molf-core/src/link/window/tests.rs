//! The window's link by sequences of events: the window's own machine and
//! another host over `ssh` — and every scenario the review of
//! 2026-10-12 found in the copies (D240, D244).

use std::time::Duration;

use super::*;
use crate::{
    link::{Effect as E, Event as L, RESTART_TRIES, Timer},
    retry::{QUICK, SLOW},
};

const T0: SystemTime = SystemTime::UNIX_EPOCH;
const AFTER: Duration = Duration::from_secs(1);

fn here() -> Link {
    Link::new(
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

fn far() -> Link {
    far_on(None, false)
}

fn far_on(platform: Option<&str>, trial: bool) -> Link {
    Link::new(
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
fn serving(mut link: Link) -> Link {
    link.apply(L::Start);
    let a = link.attempt();
    for effect in link.apply(L::Reached(a)) {
        if let Effect::TakeSeat(a) = effect {
            link.apply(Event::Seat(a, Seat::Taken));
        }
    }
    link.apply(L::Synced(a, Ok(()), T0));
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

/// D222: three quick tries, then once a minute; what `ssh` said and since
/// when are kept until the host answers.
#[test]
fn an_unreachable_host_is_tried_quickly_then_once_a_minute() {
    let mut link = far();
    assert_eq!(connects(&link.apply(L::Start)), [1]);
    let mut paces = Vec::new();
    for _ in 0..4 {
        let a = link.attempt();
        paces.extend(waits(&link.apply(L::Failed(a, unreachable(), T0))));
        assert_eq!(connects(&link.apply(L::Fired(Timer::Retry(a), T0))), [a + 1]);
    }
    assert_eq!(paces, [QUICK, QUICK, SLOW, SLOW]);
    assert_eq!((link.tries(), link.away_since()), (4, Some(T0)));
    assert_eq!(link.last_said(), Some(&unreachable()));
    assert_eq!(link.state(), &LinkState::Reconnecting, "a retry does not flicker to Connecting");

    link.apply(L::TryNow { replace: false });
    assert_eq!(link.tries(), 0, "asked for: quick tries again");
    assert_eq!(link.state(), &LinkState::Connecting);
    let a = link.attempt();
    assert_eq!(waits(&link.apply(L::Failed(a, unreachable(), T0))), [QUICK]);
    let link = serving(link);
    assert_eq!((link.tries(), link.away_since(), link.last_said()), (0, None, None));
}

/// D240: a try given up on for a newer one still reports its end; it is not
/// the end of the try now running — no question closed, no retry on top.
#[test]
fn the_end_of_an_earlier_try_is_not_the_current_ones() {
    let mut link = away(far(), 1);
    let old = link.attempt();
    link.apply(L::TryNow { replace: false });
    let new = link.attempt();
    assert!(new > old);
    assert_eq!(link.apply(Event::Question), [Effect::Ask, Effect::Asking(true)]);
    assert_eq!(link.apply(L::Failed(old, Failure::Closed, T0)), [], "the killed ssh's end");
    assert_eq!(link.apply(L::Closed { attempt: old, intended: false, at: T0 }), []);
    assert_eq!(link.state(), &LinkState::Connecting);
    assert_eq!(link.last_said(), Some(&unreachable()), "not the killed one's words");
    // Its timer, set before the person asked, is stale too.
    assert_eq!(link.apply(L::Fired(Timer::Retry(old), T0)), []);
}

/// D213, D247: a question lives as long as its try; a no is the try's
/// answer and is read once; a question of no try is declined; a new try
/// closes the questions of the one it replaces, before it starts.
#[test]
fn a_question_goes_with_its_try() {
    let mut link = far();
    link.apply(L::Start);
    assert_eq!(link.apply(Event::Question), [Effect::Ask, Effect::Asking(true)]);
    assert_eq!(link.apply(Event::Question), [Effect::Ask]);
    assert_eq!(link.apply(Event::Answered { no: false }), []);
    assert_eq!(link.apply(Event::Answered { no: true }), [Effect::Asking(false)]);
    let a = link.attempt();
    link.apply(L::Failed(a, unreachable(), T0));
    assert!(matches!(link.state(), LinkState::SignInFailed(_)), "a no is a refused sign-in");
    assert_eq!(link.apply(Event::Question), [Effect::Decline], "nobody tries now");

    let mut link = far();
    link.apply(L::Start);
    link.apply(Event::Question);
    let a = link.attempt();
    let effects = link.apply(L::Reached(a));
    assert_eq!(effects[..2], [Effect::CloseQuestions, Effect::Asking(false)], "answered: its questions close");

    let mut link = far();
    link.apply(L::Start);
    link.apply(Event::Question);
    link.apply(Event::Answered { no: true });
    link.apply(Event::Question);
    assert_eq!(
        link.apply(L::TryNow { replace: false })[..3],
        [
            Effect::CloseQuestions,
            Effect::Asking(false),
            Effect::Link(E::Connect { attempt: 2, replace: false, start: true })
        ]
    );
    let effects = link.apply(L::Failed(2, unreachable(), T0));
    assert_eq!(waits(&effects), [QUICK], "the no was the replaced try's");
}

/// D213: a refused sign-in or a no to `ssh` is not tried again; nor is a
/// host being tried from "Add a host" (D221).
#[test]
fn a_refused_sign_in_and_a_trial_wait_for_the_person() {
    let denied = Failure::Said("user@devbox: Permission denied (publickey).".into());
    let mut link = far();
    link.apply(L::Start);
    assert!(waits(&link.apply(L::Failed(1, denied.clone(), T0))).is_empty());
    assert_eq!(link.state(), &LinkState::SignInFailed(denied));

    let mut link = far_on(None, true);
    link.apply(L::Start);
    assert!(waits(&link.apply(L::Failed(1, unreachable(), T0))).is_empty());
    assert_eq!(link.state(), &LinkState::Failed(unreachable()));
    assert_eq!(link.tries(), 0);
}

/// This machine's daemon failing to start leaves the window nothing to
/// show but why; it is not tried again by itself.
#[test]
fn this_machines_failure_opens_the_window() {
    let mut link = here();
    link.apply(L::Start);
    let failure = Failure::Here("no socket".into());
    assert_eq!(link.apply(L::Failed(1, failure.clone(), T0)), [Effect::ShowWindow, changed()]);
    assert_eq!(link.state(), &LinkState::Failed(failure));
}

/// DM13–DM20: after `Restarting` the end is not molf's, and the next
/// daemon is tried for, every second, while the old one steps aside.
#[test]
fn a_restart_tries_for_the_next_daemon() {
    let mut link = serving(here());
    link.apply(L::Restart);
    assert_eq!(link.apply(Event::ShuttingDown), [], "not a quit");
    let a = link.attempt();
    assert_eq!(waits(&link.apply(L::Closed { attempt: a, intended: true, at: T0 })), [AFTER]);
    link.apply(L::Fired(Timer::Hold, T0));
    for _ in 0..RESTART_TRIES {
        let a = link.attempt();
        link.apply(L::Fired(Timer::Retry(a), T0));
        let a = link.attempt();
        assert_eq!(waits(&link.apply(L::Failed(a, Failure::Here("busy".into()), T0))), [AFTER]);
    }
    let a = link.attempt();
    link.apply(L::Fired(Timer::Retry(a), T0));
    let a = link.attempt();
    assert!(link.apply(L::Failed(a, Failure::Here("busy".into()), T0)).contains(&Effect::ShowWindow));
}

/// D313: for `RESTART_HOLD` after a restart the window starts no daemon —
/// whoever restarted it starts the next one, of the build they meant — and
/// a try that finds none spends nothing; after it, the window starts its
/// own as after any loss. A daemon reached ends the hold at once.
#[test]
fn a_restart_holds_the_start_for_whoever_restarted() {
    let starts = |effects: &[Effect]| -> Vec<bool> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Link(E::Connect { start, .. }) => Some(*start),
                _ => None,
            })
            .collect()
    };
    let mut link = serving(here());
    let restarted = link.apply(L::Restart);
    assert!(restarted.contains(&Effect::Link(E::Schedule(Timer::Hold, crate::link::RESTART_HOLD))), "{restarted:?}");
    let a = link.attempt();
    link.apply(L::Closed { attempt: a, intended: true, at: T0 });
    for _ in 0..RESTART_TRIES * 3 {
        let a = link.attempt();
        assert_eq!(starts(&link.apply(L::Fired(Timer::Retry(a), T0))), [false], "only connects");
        let a = link.attempt();
        let failed = link.apply(L::Failed(a, Failure::Here("no daemon".into()), T0));
        assert!(!failed.contains(&Effect::ShowWindow), "held tries spend nothing");
    }
    link.apply(L::Fired(Timer::Hold, T0));
    let a = link.attempt();
    assert_eq!(starts(&link.apply(L::Fired(Timer::Retry(a), T0))), [true], "the hold over, its own");

    // Reached within the hold: the next loss is a loss like any.
    let mut link = serving(here());
    link.apply(L::Restart);
    let a = link.attempt();
    link.apply(L::Closed { attempt: a, intended: true, at: T0 });
    let a = link.attempt();
    assert_eq!(starts(&link.apply(L::Fired(Timer::Retry(a), T0))), [false]);
    let a = link.attempt();
    link.apply(L::Reached(a));
    link.apply(L::Closed { attempt: a, intended: false, at: T0 });
    let a = link.attempt();
    assert_eq!(starts(&link.apply(L::Fired(Timer::Retry(a), T0))), [true]);
}

/// DM13–DM20: for its first two seconds a restart reads as connected —
/// no "Not connected" flashes for a daemon that is back within one — and
/// after them as what it is.
#[test]
fn a_restart_is_quiet_for_its_first_seconds() {
    let mut link = serving(here());
    let restarted = link.apply(L::Restart);
    assert!(restarted.contains(&Effect::Link(E::Schedule(Timer::Grace, crate::link::RESTART_GRACE))), "{restarted:?}");
    let a = link.attempt();
    link.apply(L::Closed { attempt: a, intended: false, at: T0 });
    assert_eq!(crate::status::of(&link.link).need, None);
    assert!(link.apply(L::Fired(Timer::Grace, T0)).contains(&changed()), "the window is drawn again");
    assert_eq!(crate::status::of(&link.link).need, Some(crate::status::Kind::Note));
}

/// PR16, D105: stopped on purpose, this machine's daemon takes molf with
/// it and another host's waits to be started; lost, each is tried
/// again after its own delay.
#[test]
fn a_closed_line_quits_or_waits_or_tries_again() {
    let mut link = serving(here());
    assert_eq!(link.apply(Event::ShuttingDown), [Effect::Quit]);
    assert_eq!(link.apply(L::Closed { attempt: 1, intended: true, at: T0 }), [Effect::Quit]);

    let mut link = serving(far());
    assert_eq!(link.apply(Event::ShuttingDown), []);
    link.apply(L::Closed { attempt: 1, intended: true, at: T0 });
    assert_eq!(link.state(), &LinkState::Stopped);
    assert_eq!(connects(&link.apply(L::TryNow { replace: false })), [2], "Start");

    let mut link = serving(here());
    assert_eq!(waits(&link.apply(L::Closed { attempt: 1, intended: false, at: T0 })), [AFTER]);
    let mut link = serving(far());
    assert_eq!(waits(&link.apply(L::Closed { attempt: 1, intended: false, at: T0 })), [QUICK]);
    assert_eq!(link.state(), &LinkState::Reconnecting);
    assert_eq!(link.away_since(), Some(T0));
}

/// The seat (A4): asked for before the list; another process holding it
/// hands this start over, or — once the windows are shown — is said; the
/// link going down before the answer is logged once, and its close retries.
#[test]
fn the_seat_comes_before_the_list() {
    let mut link = here();
    link.apply(L::Start);
    assert_eq!(link.apply(L::Reached(1)), [Effect::TakeSeat(1)]);
    assert_eq!(link.apply(Event::Seat(1, Seat::Taken)), [Effect::Link(E::Subscribe(1))]);

    let mut link = here();
    link.apply(L::Start);
    link.apply(L::Reached(1));
    assert_eq!(link.apply(Event::Seat(1, Seat::HeldElsewhere { restored: false })), [Effect::HandOver]);

    let mut link = here();
    link.apply(L::Start);
    link.apply(L::Reached(1));
    link.apply(Event::Seat(1, Seat::HeldElsewhere { restored: true }));
    assert_eq!(link.state(), &LinkState::SeatTaken);

    let mut link = here();
    link.apply(L::Start);
    link.apply(L::Reached(1));
    assert_eq!(link.apply(Event::Seat(1, Seat::LineDown)), [Effect::SeatLost]);
    link.apply(L::Closed { attempt: 1, intended: false, at: T0 });
    link.apply(L::Fired(Timer::Retry(1), T0));
    link.apply(L::Reached(2));
    assert_eq!(link.apply(Event::Seat(2, Seat::LineDown)), [], "said once");
    assert_eq!(link.state(), &LinkState::Reconnecting);
}

/// Only this machine's link holds the seat: another host's goes
/// straight to its list, and neither its daemon stopping nor a window
/// asked for is anything to it.
#[test]
fn another_host_holds_no_seat() {
    let mut link = far();
    link.apply(L::Start);
    assert_eq!(link.apply(L::Reached(1)), [Effect::Link(E::Subscribe(1))]);
    let ask = OpenRequest { request_id: "r".into(), cwd: None, stop_all: false };
    assert_eq!(link.apply(Event::OpenAsked(ask)), []);
    link.apply(L::Synced(1, Ok(()), T0));
    assert_eq!(link.apply(Event::ShuttingDown), []);
}

/// A window another `molf` asked for before the list is opened after it.
#[test]
fn a_window_asked_for_before_the_list_is_opened_after_it() {
    let mut link = here();
    link.apply(L::Start);
    link.apply(L::Reached(1));
    let ask = OpenRequest { request_id: "r".into(), cwd: None, stop_all: false };
    assert_eq!(link.apply(Event::OpenAsked(ask.clone())), []);
    link.apply(Event::Seat(1, Seat::Taken));
    let effects = link.apply(L::Synced(1, Ok(()), T0));
    assert!(effects.contains(&Effect::OpenWindow(ask.clone())));
    assert_eq!(link.apply(Event::OpenAsked(ask.clone())), [Effect::OpenWindow(ask)]);
}

/// A list that does not come: said, and the window opens to say it.
#[test]
fn no_list_is_said() {
    let mut link = here();
    link.apply(L::Start);
    link.apply(L::Reached(1));
    link.apply(Event::Seat(1, Seat::Taken));
    let effects = link.apply(L::Synced(1, Err(None), T0));
    assert!(effects.contains(&Effect::ShowWindow));
    assert_eq!(link.state(), &LinkState::NoSessionList(None));
    // An answer of a connection that is over is no news.
    link.apply(L::Closed { attempt: 1, intended: false, at: T0 });
    assert_eq!(link.apply(L::Synced(1, Err(None), T0)), []);
    assert_eq!(link.state(), &LinkState::Reconnecting);

    // Another host's waits as long as the connection lives, and says a
    // refusal where its rows are.
    let mut link = far();
    link.apply(L::Start);
    link.apply(L::Reached(1));
    assert_eq!(link.apply(L::Synced(1, Err(None), T0)), [changed()]);
    assert_eq!(link.state(), &LinkState::NoSessionList(None));
}

/// D212, D245: a missing server that this machine's runs as is put there
/// D345: Stop ends the copy and says what is true — the server is still
/// not there — not that something failed; the copy's last word changes
/// nothing, and Try again copies anew.
#[test]
fn a_stopped_copy_is_a_missing_server_and_try_again_copies() {
    let missing = Refusal::ServerMissing { build: "b".into(), platform: "Linux x86_64".into(), path: "/p".into() };
    let mut link = far_on(Some("Linux x86_64"), false);
    link.apply(L::Start);
    link.apply(Event::Refused(1, missing.clone()));
    link.apply(Event::Installing { sent: 50, size: 100 });
    assert!(link.apply(Event::StopInstall).contains(&Effect::StopInstall));
    assert_eq!(link.state(), &LinkState::Refused(missing.clone()));
    link.apply(Event::Installed(Err(Failure::Closed)));
    assert_eq!(link.state(), &LinkState::Refused(missing.clone()), "the killed copy's outcome is nobody's");
    assert!(!link.apply(Event::StopInstall).contains(&Effect::StopInstall), "nothing to stop");

    link.apply(L::TryNow { replace: false });
    let a = link.attempt();
    assert_eq!(link.apply(Event::Refused(a, missing))[0], Effect::Install("/p".into()));
}

/// once a run; a copy that fails says why, and Try again copies again.
#[test]
fn a_missing_server_is_put_there_once() {
    let missing = Refusal::ServerMissing { build: "b".into(), platform: "Linux x86_64".into(), path: "/p".into() };
    let mut link = far_on(Some("Linux x86_64"), false);
    link.apply(L::Start);
    assert_eq!(link.apply(Event::Refused(1, missing.clone()))[0], Effect::Install("/p".into()));
    link.apply(Event::Installing { sent: 50, size: 100 });
    assert_eq!(link.state(), &LinkState::Installing { sent: 50, size: 100, missing: missing.clone() });
    link.apply(Event::Installed(Err(Failure::NoAnswer)));
    assert_eq!(link.state(), &LinkState::InstallFailed { failure: Failure::NoAnswer, missing: missing.clone() });
    link.apply(L::TryNow { replace: false });
    let a = link.attempt();
    assert_eq!(link.apply(Event::Refused(a, missing.clone()))[0], Effect::Install("/p".into()), "again");
    assert_eq!(connects(&link.apply(Event::Installed(Ok(())))), [a + 1]);
    let a = link.attempt();
    link.apply(Event::Refused(a, missing.clone()));
    assert_eq!(link.state(), &LinkState::Refused(missing), "put there once; it did not serve");

    let mut link = far_on(Some("Darwin arm64"), false);
    link.apply(L::Start);
    link.apply(Event::Refused(
        1,
        Refusal::ServerMissing { build: "b".into(), platform: "Linux x86_64".into(), path: "/p".into() },
    ));
    assert!(matches!(link.state(), LinkState::Refused(_)), "this machine's does not run there");
}

/// D221, D218: the name given in "Add a host" goes to the daemon once
/// one there answers.
#[test]
fn a_name_waits_for_a_daemon() {
    let mut link = far_on(None, true);
    link.apply(L::Start);
    link.apply(Event::Adopted { name: Some("box".into()) });
    assert!(!link.trial());
    let effects = link.apply(L::Reached(1));
    assert_eq!(effects, [Effect::GiveName("box".into()), Effect::Link(E::Subscribe(1))]);
    let mut link = serving(far());
    assert_eq!(link.apply(Event::Adopted { name: Some("box".into()) }), [Effect::GiveName("box".into())]);
}

/// Whatever comes after the client said it is going is nothing.
#[test]
fn a_leaving_client_tries_nothing() {
    let mut link = serving(far());
    link.apply(L::Leaving);
    assert_eq!(link.apply(L::Closed { attempt: 1, intended: false, at: T0 }), []);
}

/// Only `ssh`'s own words, or a refused handshake, say it did not let molf
/// in.
#[test]
fn only_ssh_or_the_handshake_refuse_a_sign_in() {
    assert!(Failure::Said("Host key verification failed.".into()).refused_sign_in());
    assert!(Failure::NotLetIn("x".into()).refused_sign_in());
    assert!(!Failure::NoSsh("Permission denied".into()).refused_sign_in());
}
