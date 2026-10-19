//! The ports the sessions listen on (D330): looked at a moment after a
//! session prints — a server that comes up says so, and so does one that
//! stops in front of its shell — and again every so often while some
//! session has a cwd, including detached servers that start without output
//! (D420). Only a subscribed window keeps the scans running.

use std::{
    sync::{
        Arc, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use molf_proto::{CallError, SessionId};

use super::Hub;
use crate::{contain::contain, ports::SessionRoot};

/// How long after output the ports are looked at: a server prints its
/// address as it starts listening, or a moment before. On macOS a look
/// runs external programs, so it is rarer.
const AFTER_OUTPUT: Duration = if cfg!(target_os = "macos") { Duration::from_secs(3) } else { Duration::from_secs(1) };

/// Detached listeners may start silently, so a cwd also keeps this armed.
const WHILE_LISTENING: Duration = Duration::from_secs(10);

/// Which of the two waits a look comes from: each is armed once at a time,
/// apart, so that output while the long one runs still gets its short one.
#[derive(Clone, Copy)]
enum Wait {
    Output,
    Listening,
}

impl Hub {
    /// One look at the ports after output, unless one is already coming.
    pub(super) fn arm_ports(self: &Arc<Self>) {
        self.arm_look(Wait::Output);
    }

    pub(super) fn arm_periodic_ports(self: &Arc<Self>) {
        self.arm_look(Wait::Listening);
    }

    fn ports_watched(&self) -> bool {
        self.registry.lock().unwrap().has_port_viewers()
    }

    fn armed(&self, wait: Wait) -> &AtomicBool {
        match wait {
            Wait::Output => &self.ports_armed,
            Wait::Listening => &self.ports_recheck,
        }
    }

    fn arm_look(self: &Arc<Self>, wait: Wait) {
        if self.armed(wait).swap(true, Ordering::AcqRel) {
            return;
        }
        if !cfg!(any(target_os = "linux", target_os = "macos")) || !self.ports_watched() {
            self.armed(wait).store(false, Ordering::Release);
            return;
        }
        let delay = match wait {
            Wait::Output => AFTER_OUTPUT,
            Wait::Listening => WHILE_LISTENING,
        };
        let hub = Arc::downgrade(self);
        self.clock.after(delay, move || {
            let Some(hub) = hub.upgrade() else { return };
            // Output from here on asks for a look of its own.
            if matches!(wait, Wait::Output) {
                hub.armed(wait).store(false, Ordering::Release);
            }
            if !hub.ports_watched() {
                hub.armed(wait).store(false, Ordering::Release);
                return;
            }
            // On a thread of its own: a look that walks every process of a
            // busy host takes milliseconds the clock owes the folders'
            // timers.
            let spawned = std::thread::Builder::new().name("ports".into()).spawn({
                let hub = hub.clone();
                move || {
                    // `/proc` and `lsof` read: a shape not foreseen ends the
                    // look, not the daemon (D343); output asks for the next.
                    let again = contain("ports", || hub.look_at_ports(matches!(wait, Wait::Listening)));
                    if matches!(wait, Wait::Listening) {
                        hub.armed(wait).store(false, Ordering::Release);
                    }
                    if again == Some(true) {
                        hub.arm_look(Wait::Listening);
                    }
                }
            });
            if let Err(error) = spawned {
                hub.armed(wait).store(false, Ordering::Release);
                tracing::warn!("no thread to look at the ports: {error}");
            }
        });
    }

    /// Looks, and tells every window about each session whose ports
    /// changed. Returns whether a session still needs periodic discovery.
    fn look_at_ports(&self, refresh: bool) -> bool {
        // Held until the answer is in the sessions: of two looks at once,
        // the older answer must not land after the newer one. Taken before
        // anything else, and nothing takes it after another lock. Only a
        // look takes it, so a look that panicked holding it (D343) left
        // nothing behind but what the last look saw.
        let mut looked = self.ports.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.ports_watched() {
            return false;
        }
        let entries = self.entries();
        let sessions = roots(&entries);
        if sessions.is_empty() {
            return false;
        }
        if let Some(found) = looked.look(&sessions, refresh) {
            for entry in &entries {
                let ports = found.get(&entry.id).cloned().unwrap_or_default();
                let changed = {
                    let mut meta = entry.meta.lock().unwrap();
                    let changed = meta.ports != ports;
                    meta.ports = ports;
                    changed
                };
                if changed {
                    self.changed(entry);
                }
            }
        }
        drop(looked);
        sessions.iter().any(|s| s.cwd.is_absolute())
            || entries.iter().any(|entry| !entry.meta.lock().unwrap().ports.is_empty())
    }

    /// The × on a port's chip (D432): what listens on `port` among the
    /// session's processes stopped, then the ports looked at again, so its
    /// chip goes now rather than at the next look. Blocks for as long as
    /// the server takes to leave, the grace (three seconds) and a little
    /// at most: a thread's.
    pub fn stop_port(&self, session: SessionId, port: u16) -> Result<(), CallError> {
        self.find(session)?;
        let entries = self.entries();
        // What must live: every session's program and its agent, not only
        // this one's — a listener of this session is never another's, but
        // a group it shares might hold one.
        let spared: Vec<u32> = entries
            .iter()
            .flat_map(|entry| {
                let program = entry.live().filter(|s| s.is_alive()).map(|s| s.pid());
                let agent = entry.meta.lock().unwrap().agent.run().and_then(molf_agents::run_pid);
                program.into_iter().chain(agent)
            })
            .collect();
        crate::ports::stop::stop(session, port, &roots(&entries), &spared, self.timing.port_grace)?;
        // `/proc` and `lsof` read again: a shape not foreseen leaves the
        // chip to the next look, not the daemon (D343).
        contain("ports", || self.look_at_ports(true));
        Ok(())
    }
}

/// The sessions as the ports are attributed to them: each one's program,
/// folder and last activity (D330, D420).
fn roots(entries: &[Arc<crate::entry::Entry>]) -> Vec<SessionRoot> {
    entries
        .iter()
        .map(|entry| SessionRoot {
            id: entry.id,
            pid: entry.live().filter(|s| s.is_alive()).map(|s| s.pid()),
            cwd: entry.meta.lock().unwrap().cwd.cwd().to_path_buf(),
            active: entry.last_active.load(Ordering::Relaxed),
        })
        .collect()
}
