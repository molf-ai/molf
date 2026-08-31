//! The plugin handle: what a plugin is used through from the outside.
//!
//! The handle knows nothing about the window or about drawing — it can send an
//! event, hand over the queue of answers and show the counters. Everything to
//! do with display lives one floor above.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use futures::channel::mpsc::UnboundedReceiver;
use crate::plugin::Event;

use crate::plugin::envelope::{Envelope, EventId};
use crate::plugin::watchdog::Watchdog;

/// The counters. Shared by the plugin thread, the watchdog and the window.
#[derive(Debug, Default)]
pub struct Stats {
    /// How many times the plugin has been called.
    pub calls: AtomicU64,
    /// How many programs have been run at its request.
    pub effects_run: AtomicU64,
    /// The duration of the last call.
    pub last_call_micros: AtomicU64,
    /// How many events the plugin has in flight, including those that will
    /// produce effect answers.
    pub pending: AtomicU64,
    /// When the event with this number was sent — so that the window can
    /// measure the whole round trip and not just its own part of it.
    pub sent_at: Mutex<Option<(EventId, Instant)>>,
}

pub struct PluginHandle {
    pub id: String,
    pub runtime: &'static str,
    tx: Sender<(EventId, Instant, Event)>,
    rx: Option<UnboundedReceiver<Envelope>>,
    stats: Arc<Stats>,
    watchdog: Arc<Watchdog>,
    next_event: AtomicU64,
}

impl PluginHandle {
    pub(crate) fn new(
        id: String,
        runtime: &'static str,
        tx: Sender<(EventId, Instant, Event)>,
        rx: UnboundedReceiver<Envelope>,
        stats: Arc<Stats>,
        watchdog: Arc<Watchdog>,
    ) -> Self {
        Self {
            id,
            runtime,
            tx,
            rx: Some(rx),
            stats,
            watchdog,
            next_event: AtomicU64::new(0),
        }
    }

    /// Send an event. Returns the number by which the answer can be
    /// recognised.
    pub fn send(&self, event: Event) -> EventId {
        let id = EventId(self.next_event.fetch_add(1, Ordering::Relaxed));
        self.stats.pending.fetch_add(1, Ordering::Relaxed);
        *self.stats.sent_at.lock().unwrap() = Some((id, Instant::now()));
        let _ = self.tx.send((id, Instant::now(), event));
        id
    }

    /// Hand the queue of answers to whoever is going to listen on it.
    ///
    /// The window takes it once and awaits on it asynchronously; tests do not
    /// take the queue and use [`PluginHandle::drain`] instead.
    pub fn take_updates(&mut self) -> Option<UnboundedReceiver<Envelope>> {
        self.rx.take()
    }

    /// Collect whatever has piled up, without blocking. For tests.
    pub fn drain(&mut self) -> Vec<Envelope> {
        let mut out = Vec::new();
        let Some(rx) = self.rx.as_mut() else {
            return out;
        };
        while let Ok(envelope) = rx.try_recv() {
            out.push(envelope);
        }
        out
    }

    pub fn stats(&self) -> &Arc<Stats> {
        &self.stats
    }

    /// Whether the plugin has unfinished work.
    pub fn busy(&self) -> bool {
        self.stats.pending.load(Ordering::Relaxed) > 0
    }

    /// When the event with this number was sent.
    pub fn sent_at(&self, id: EventId) -> Option<Instant> {
        match *self.stats.sent_at.lock().unwrap() {
            Some((sent_id, at)) if sent_id == id => Some(at),
            _ => None,
        }
    }
}

impl Drop for PluginHandle {
    fn drop(&mut self) {
        // The plugin thread will exit on its own once the channel closes; the
        // watchdog has to be woken, otherwise it stays asleep on the condition
        // variable.
        self.watchdog.stop();
    }
}
