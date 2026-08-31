//! The plugin model: snapshot delivery and the link to the window.
//!
//! A model, not a view: it has no drawing of its own. It owns the plugin
//! handle, the latest snapshot and the metrics, and it can be exercised in
//! tests without a window. The views (the panel, the status bar) are
//! **subscribed** to it — which is why an arriving snapshot redraws only what
//! shows it and not the whole window.
//!
//! Delivery is built on events and nothing else. The delivery task sleeps on
//! the channel; a send from the plugin thread wakes its waker, the waker
//! queues the continuation on the main thread, and the queue wakes the event
//! loop. No timers, no polling: at idle this task never wakes up once. Zed
//! builds terminal output, language server diagnostics and git status the same
//! way.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{Context, Entity, EventEmitter, Task};
use crate::ui::{Node, StatusItem, Tone};
use crate::plugin::{Event};
use crate::plugin::{Envelope, EventId, Health, PluginHandle, Update};

use crate::metrics::{Metrics, RoundTrip};

/// The coalescing window for selection events.
///
/// Moving through a list is a dozen meaningful events per second, and the
/// plugin only needs the start and the end of the run. The first event goes
/// out immediately so that the response does not lag; the rest pile up.
const SELECT_WINDOW: Duration = Duration::from_millis(120);

/// A message for the human that came from the plugin.
#[derive(Debug, Clone)]
pub enum PluginNotice {
    /// Say something to the human.
    Toast { text: String, tone: Tone },
    /// Put text into an input field. The plugin's only way to touch a buffer
    /// the host owns.
    SetInput { id: String, value: String },
}

pub struct PluginModel {
    handle: PluginHandle,
    /// The latest accepted snapshot. A shared pointer: the tree is copied
    /// neither during delivery nor during drawing.
    snapshot: Option<Arc<Node>>,
    status: Option<StatusItem>,
    health: Health,
    metrics: Metrics,
    /// The accumulated selection event and the timer that will send it on.
    ///
    /// The timer only lives while a run is in progress. In the previous
    /// version the accumulated event never went out at all — the method that
    /// handed it over was called from nowhere, and the plugin was left with a
    /// stale selection.
    pending_select: Option<Event>,
    select_flush: Option<Task<()>>,
    last_select_sent: Option<Instant>,
}

impl EventEmitter<PluginNotice> for PluginModel {}

impl PluginModel {
    pub fn new(handle: PluginHandle) -> Self {
        Self {
            handle,
            snapshot: None,
            status: None,
            health: Health::Ok,
            metrics: Metrics::new(),
            pending_select: None,
            select_flush: None,
            last_select_sent: None,
        }
    }

    /// Start snapshot delivery.
    ///
    /// The task lives at the application level rather than on the entity. The
    /// difference is not theoretical: an entity task woke from another thread
    /// with a delay of up to a second — the envelope sat in the channel while
    /// the delivery task slept until something unrelated woke the loop. An
    /// application task is woken straight away; verified by measurement in
    /// this very window.
    pub fn start_delivery(model: Entity<PluginModel>, cx: &mut gpui::App) {
        let Some(mut updates) = model.update(cx, |model, _| model.handle.take_updates()) else {
            return;
        };
        cx.spawn(async move |cx| {
            while let Some(first) = updates.next().await {
                model.update(cx, |model: &mut PluginModel, cx| {
                    let started = Instant::now();
                    let mut batch = Batch::new(first);
                    // Pick up everything that piled up while we were waking:
                    // one window update for the whole batch. No timer — the
                    // plugin only answers events, the stream is bounded by
                    // construction, and draining by content gives us
                    // coalescing for free.
                    while let Ok(next) = updates.try_recv() {
                        batch.push(next);
                    }
                    model.apply(batch, started, cx);
                });
            }
        })
        .detach();
    }

    pub fn snapshot(&self) -> Option<&Arc<Node>> {
        self.snapshot.as_ref()
    }

    pub fn status(&self) -> Option<&StatusItem> {
        self.status.as_ref()
    }

    pub fn health(&self) -> &Health {
        &self.health
    }

    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    pub fn runtime(&self) -> &'static str {
        self.handle.runtime
    }

    /// Send an event to the plugin.
    pub fn emit(&mut self, event: Event) -> EventId {
        self.handle.send(event)
    }

    /// A change of selection: the first event of a run goes out at once, the
    /// rest are coalesced and sent on as one when the run ends.
    pub fn select(&mut self, list: String, row: String, cx: &mut Context<Self>) {
        let _ = list;
        let event = Event::Select(row);
        let fresh = self.last_select_sent.map(|t| t.elapsed() >= SELECT_WINDOW).unwrap_or(true);
        if fresh {
            self.last_select_sent = Some(Instant::now());
            self.pending_select = None;
            self.handle.send(event);
            return;
        }
        self.pending_select = Some(event);
        if self.select_flush.is_none() {
            self.select_flush = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SELECT_WINDOW).await;
                let _ = this.update(cx, |model: &mut PluginModel, _| {
                    model.select_flush = None;
                    if let Some(event) = model.pending_select.take() {
                        model.last_select_sent = Some(Instant::now());
                        model.handle.send(event);
                    }
                });
            }));
        }
    }

    /// Apply a batch of updates — one window update for everything that
    /// arrived at once.
    fn apply(&mut self, batch: Batch, started: Instant, cx: &mut Context<Self>) {
        let Batch { panel, status, health, notices, inputs, cause, call, queued, count: _ } = batch;

        if let Some(panel) = panel {
            self.snapshot = Some(panel);
        }
        if let Some(status) = status {
            self.status = Some(status);
        }
        if let Some(health) = health {
            self.health = health;
        }
        for (id, value) in inputs {
            cx.emit(PluginNotice::SetInput { id, value });
        }
        for notice in notices {
            cx.emit(notice);
        }

        if let Some(event) = cause {
            if let Some(sent) = self.handle.sent_at(event) {
                self.metrics.push(RoundTrip {
                    event,
                    call,
                    queued,
                    applied: started.elapsed(),
                    total: sent.elapsed(),
                    painted: None,
                });
            }
        }

        cx.notify();
    }
}

/// A batch of updates, coalesced by the rule "the last one wins".
///
/// The human would not have seen the intermediate snapshots between two frames
/// anyway; messages and fatal states, on the other hand, are all kept and in
/// order.
struct Batch {
    panel: Option<Arc<Node>>,
    status: Option<StatusItem>,
    health: Option<Health>,
    notices: Vec<PluginNotice>,
    inputs: Vec<(String, String)>,
    cause: Option<EventId>,
    call: Duration,
    queued: Duration,
    count: usize,
}

impl Batch {
    fn new(first: Envelope) -> Self {
        let mut batch = Self {
            panel: None,
            status: None,
            health: None,
            notices: Vec::new(),
            inputs: Vec::new(),
            cause: None,
            call: Duration::ZERO,
            queued: Duration::ZERO,
            count: 0,
        };
        batch.push(first);
        batch
    }

    fn push(&mut self, envelope: Envelope) {
        self.count += 1;
        self.cause = envelope.cause.or(self.cause);
        self.call = self.call.max(Duration::from_micros(envelope.call_micros));
        self.queued = self.queued.max(envelope.queued_at.elapsed());
        match envelope.update {
            Update::Panel(node) => self.panel = Some(node),
            Update::Status(status) => self.status = Some(status),
            Update::Health(health) => self.health = Some(health),
            Update::SetInput { id, value } => self.inputs.push((id, value)),
            Update::Notify { text, tone } => self.notices.push(PluginNotice::Toast { text, tone }),
        }
    }
}
