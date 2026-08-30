//! The clock. It exists for one reason: so that the watchdog can be checked by
//! a test without waiting out real seconds.
//!
//! Without it, checking that "the plugin is marked unresponsive after three
//! seconds" would cost three seconds on every run — and it simply would never
//! have been written.

use std::sync::Mutex;
use std::time::{Duration, Instant};

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> Instant;

    /// How long a single sleep is allowed to last.
    ///
    /// The real clock hands back whatever was requested; the test clock cuts
    /// it down to milliseconds, because time is driven by the test and the
    /// watchdog has to wake up regularly and check against the clock. Because
    /// of that the trait knows nothing about condition variables or locks: the
    /// watchdog does the waiting itself, and the clock only says how long to
    /// wait.
    fn cap(&self, requested: Option<Duration>) -> Option<Duration>;
}

/// The real clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn cap(&self, requested: Option<Duration>) -> Option<Duration> {
        requested
    }
}

/// A clock driven by the test.
pub struct TestClock {
    now: Mutex<Instant>,
}

impl TestClock {
    pub fn new() -> Self {
        Self { now: Mutex::new(Instant::now()) }
    }

    /// Move time forward.
    pub fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
    }
}

impl Default for TestClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for TestClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }

    fn cap(&self, _requested: Option<Duration>) -> Option<Duration> {
        Some(Duration::from_millis(1))
    }
}
