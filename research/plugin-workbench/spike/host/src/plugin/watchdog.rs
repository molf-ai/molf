//! The watchdog: it notices that a plugin has been thinking for longer than it
//! was given, and interrupts it.
//!
//! It is built **on events, not on polling**, and that is a matter of
//! principle. In the previous version the watchdog slept for fifty
//! milliseconds at a time and woke up twenty times a second round the clock —
//! even when the plugin had been silent for days. Twenty wakeups per second
//! per plugin, another twenty in the plugin itself, plus frames drawn just to
//! show the frame counter: that is what "CPU load at idle" was made of.
//!
//! Here the watchdog sleeps on a condition variable **with no timeout** while
//! the plugin has nothing to compute. The supervisor wakes it at the start of
//! a call and puts it back to sleep at the end. Wakeups happen exactly when
//! there is something to watch.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::plugin::clock::Clock;
use crate::plugin::port::Interrupter;

/// What the watchdog knows about its charge.
#[derive(Debug, Default)]
struct Watch {
    /// The call number and when it started. `None` means the plugin is idle.
    ///
    /// The number here is not for statistics: without it a watchdog that had
    /// reported a hang once would never fire again — it only cleared the
    /// "already reported" flag when it caught a gap between calls, and a
    /// restart with a new call fitted entirely inside its sleep. The plugin
    /// then hung forever.
    busy: Option<(u64, Instant)>,
    stopped: bool,
}

pub struct Watchdog {
    state: Mutex<Watch>,
    wake: Condvar,
    /// How many times the watchdog has stepped in.
    pub interrupts: AtomicU64,
}

impl Watchdog {
    /// Start the watchdog. Returns the handle the supervisor uses to mark the
    /// start and the end of a call.
    pub fn spawn(
        name: &str,
        deadline: Duration,
        interrupter: Arc<dyn Interrupter>,
        clock: Arc<dyn Clock>,
        mut on_timeout: impl FnMut() + Send + 'static,
    ) -> Arc<Self> {
        let dog = Arc::new(Self {
            state: Mutex::new(Watch::default()),
            wake: Condvar::new(),
            interrupts: AtomicU64::new(0),
        });

        let watcher = Arc::clone(&dog);
        std::thread::Builder::new()
            .name(format!("molf-watchdog-{name}"))
            .spawn(move || {
                let mut reported_for: Option<u64> = None;
                let mut state = watcher.state.lock().unwrap();
                loop {
                    if state.stopped {
                        break;
                    }
                    match state.busy {
                        // The plugin is idle — sleep with no timeout. Not a
                        // single wakeup until the supervisor starts a call.
                        None => {
                            reported_for = None;
                            state = match clock.cap(None) {
                                Some(d) => watcher.wake.wait_timeout(state, d).expect("watchdog mutex").0,
                                None => watcher.wake.wait(state).expect("watchdog mutex"),
                            };
                        }
                        Some((call, started)) => {
                            let waited = clock.now().saturating_duration_since(started);
                            if waited >= deadline {
                                if reported_for != Some(call) {
                                    reported_for = Some(call);
                                    watcher.interrupts.fetch_add(1, Ordering::Relaxed);
                                    // Report and interrupt without holding the
                                    // lock: the interrupt goes into someone
                                    // else's thread.
                                    drop(state);
                                    on_timeout();
                                    interrupter.interrupt();
                                    state = watcher.state.lock().unwrap();
                                } else {
                                    // This call has already been reported;
                                    // wait for it to end.
                                    let d = clock.cap(Some(deadline)).unwrap_or(deadline);
                                    state = watcher.wake.wait_timeout(state, d).expect("watchdog mutex").0;
                                }
                            } else {
                                let left = clock.cap(Some(deadline - waited)).unwrap_or(deadline - waited);
                                state = watcher.wake.wait_timeout(state, left).expect("watchdog mutex").0;
                            }
                        }
                    }
                }
            })
            .expect("watchdog thread");

        dog
    }

    /// A call has started.
    pub fn call_started(&self, call: u64, at: Instant) {
        let mut state = self.state.lock().unwrap();
        state.busy = Some((call, at));
        self.wake.notify_all();
    }

    /// A call has ended, however it ended.
    pub fn call_finished(&self) {
        let mut state = self.state.lock().unwrap();
        state.busy = None;
        self.wake.notify_all();
    }

    /// Stop the watchdog.
    pub fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        state.stopped = true;
        self.wake.notify_all();
    }
}
