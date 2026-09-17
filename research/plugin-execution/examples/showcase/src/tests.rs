//! Four tests, no window, no daemon. The harness turns the loop itself:
//! events, timers, answers to `then` from fixtures, and the snapshot as
//! structures rather than pixels.

use super::*;
use molf::test::{live, Completion, Harness};

/// Adoption is the one thing an author cannot test by hand: it only happens
/// after an update, in a generation that did not start the process. If the
/// plugin starts a second python here, two peers answer every ping forever.
#[test]
fn an_adopted_peer_is_not_started_twice() {
    let mut h = Harness::<Showcase>::new();
    h.start_with([live(Res::Echo, Adopted::Alive)]);

    assert_eq!(h.processes().len(), 1, "the adopted peer is the only peer");
    assert!(
        h.process(Res::Echo).stdin_text().is_empty(),
        "a peer that never stopped does not need a second hello"
    );
}

/// `on_adopt = restart` is a lie detector: the descriptor came back, the
/// protocol state did not. Saying `initialize` again is the whole reason the
/// host bothers to tell us which of the two happened.
#[test]
fn a_restarted_peer_is_greeted_again() {
    let mut h = Harness::<Showcase>::new();
    h.start_with([live(Res::Echo, Adopted::Restarted)]);

    assert!(h.process(Res::Echo).stdin_text().contains(r#""method":"initialize""#));
}

/// A panel that silently ate six presses is worse than one that admits it. The
/// count is an argument, not a word glued to a number.
#[test]
fn dropped_input_becomes_one_banner_with_a_number() {
    let mut h = Harness::<Showcase>::new();
    let view = h.start();

    h.event(Event::Host(HostEvent::InputWhileBusy { dropped: 6, since_ms: 4_000 }));
    h.render(view);

    assert_eq!(h.notices().len(), 1);
    assert_eq!(h.notices()[0].arg("count"), Some(Arg::Int(6)));
}

/// A rejected form must not half-apply: the host keeps the draft, and the
/// secret in the same submit must not reach the store on the way past.
#[test]
fn a_taken_name_is_rejected_and_the_secret_stays_out_of_the_store() {
    let mut h = Harness::<Showcase>::new();
    let view = h.start();
    h.complete("ls", Completion::ok("src/\nCargo.toml\n")); // the tree now holds "src"

    h.submit(view, Part::Setup, [("name", "src"), ("token", "ghp_example")]);

    assert_eq!(h.rejects(), [("name", "e-name-taken")]);
    assert!(h.secrets().get("showcase/token").is_none());
}
