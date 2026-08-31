//! Helpers shared by the test modules, in the shape xa11y uses for its own:
//! find the app, find exactly one element, act on it, and fail loudly with the
//! tree printed when something is not there.

pub mod actions;
pub mod tree;

use std::time::{Duration, Instant};

use xa11y::*;

/// The application under test, retried briefly while it registers itself.
pub fn app_root() -> App {
    App::by_name("molf-a11y-demo", Duration::from_secs(5))
        .unwrap_or_else(|e| panic!("could not find the window: {e}"))
}

/// Exactly one element for the selector — anything else is a test bug or a
/// regression, and both should say so immediately.
pub fn one(app: &App, selector: &str) -> Element {
    let found = app
        .locator(selector)
        .elements()
        .unwrap_or_else(|e| panic!("selector {selector:?} failed: {e}"));
    assert_eq!(
        found.len(),
        1,
        "selector {selector:?} matched {} elements. App: {app}",
        found.len()
    );
    found.into_iter().next().unwrap()
}

/// What the window says about its own layout.
pub fn status(app: &App) -> String {
    one(app, "status").data().name.clone().unwrap_or_default()
}

/// Wait until the status line says what it should. Auto-waiting lives inside
/// xa11y for elements; this is the same idea for a value.
pub fn wait_status(app: &App, expected: &str) -> Duration {
    let started = Instant::now();
    loop {
        let seen = status(app);
        if seen == expected {
            return started.elapsed();
        }
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "status stayed {seen:?}, expected {expected:?}"
        );
    }
}

/// Back to a known layout: the tests share one window.
pub fn reset(app: &App) {
    app.locator("button[name='Reset layout']").press().expect("reset");
    wait_status(app, "1 panes, tab agent");
}
