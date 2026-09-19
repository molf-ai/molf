//! The first things that must be true of a running molf, seen from outside:
//! there is a window, it says who it is, and it has a terminal in it.
//!
//! Run with `cargo xtask live`.

use std::time::Duration;

use live::{AppUnderTest, named, role};

#[test]
fn the_window_is_titled_molf() {
    let app = AppUnderTest::launch(&[]);

    // GPUI puts the window's title on the root node of its tree; the first
    // window is plain `molf`, later ones are `molf — 2` (W23).
    live::one(&app, &named(role::WINDOW, "molf"));
}

#[test]
fn the_window_exposes_a_terminal() {
    let app = AppUnderTest::launch(&["--cwd", "/tmp"]);

    // `Role::Terminal` as xa11y reports it (see `role::TERMINAL`). Fails with
    // the whole tree if the terminal is ever assembled from a bare `div()`
    // and stops being a terminal to a screen reader (TS5).
    let terminals = live::wait_for(&app, role::TERMINAL, Duration::from_secs(10));
    assert!(!terminals.is_empty());
}

#[test]
fn two_applications_under_test_do_not_share_anything() {
    // What the whole layer rests on: with its own directories each launch is
    // its own application. Were they shared, the second launch would hand its
    // request to the first and exit (DM, acceptance 2), and its window would
    // never register under its own pid.
    let first = AppUnderTest::launch(&[]);
    let second = AppUnderTest::launch(&[]);

    assert_ne!(first.pid(), second.pid());
    live::one(&first, &named(role::WINDOW, "molf"));
    live::one(&second, &named(role::WINDOW, "molf"));

    let (code, _) = first.cli(&["status"]);
    assert_eq!(code, Some(0), "the first application's daemon answers on its own socket");
    assert_ne!(first.dirs().runtime, second.dirs().runtime);
}
