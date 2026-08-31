//! Fixture and helpers for the live tests.
//!
//! Each test gets **its own window**: the fixture starts the built binary,
//! waits until the platform sees it, and kills it when the test ends. That is
//! why no test has to reset anything — a fresh window is cheaper to reason
//! about than shared state.

use std::{
    ops::Deref,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use xa11y::{App, AppExt, Element};

pub mod actions;
pub mod tree;

/// A window of our own, gone when the test is.
pub struct AppUnderTest {
    process: Child,
    app: App,
}

impl AppUnderTest {
    pub fn launch() -> Self {
        preflight();

        // `CARGO_BIN_EXE_*` only exists for binaries of the *same* package, so
        // the path comes from the runner, with a guess for a direct run.
        let binary = std::env::var("MOLF_APP_BIN").unwrap_or_else(|_| {
            concat!(env!("CARGO_MANIFEST_DIR"), "/../target/release/molf-a11y-demo").to_string()
        });

        let process = Command::new(&binary)
            .env("MOLF_DEMO_QUIT_MS", "120000")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|err| panic!("could not start {binary}: {err}"));

        // By process id, not by name: a window from the previous test may
        // still be shutting down, and by name we would attach to a corpse.
        let app = App::by_pid(process.id(), Duration::from_secs(10))
            .unwrap_or_else(|err| panic!("the window never registered: {err}"));

        Self { process, app }
    }
}

impl Drop for AppUnderTest {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Deref for AppUnderTest {
    type Target = App;

    fn deref(&self) -> &App {
        &self.app
    }
}

/// A missing environment should say so in one line, not time out on D-Bus
/// somewhere deep inside the driver.
fn preflight() {
    #[cfg(target_os = "linux")]
    assert!(
        std::env::var("MOLF_A11Y_READY").is_ok(),
        "live tests need the accessibility environment — run scripts/live-tests"
    );
}

/// Exactly one element for the selector — anything else is a test bug or a
/// regression, and both should say so immediately.
pub fn one(app: &App, selector: &str) -> Element {
    let found = app
        .locator(selector)
        .elements()
        .unwrap_or_else(|err| panic!("selector {selector:?} failed: {err}"));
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

/// Wait until the status line says what it should. xa11y auto-waits for
/// elements; this is the same idea for a value.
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
