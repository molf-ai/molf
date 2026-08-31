//! The plugin thread: the only place where a plugin does anything.
//!
//! The loop is simple — take an event, call the plugin, hand back what it
//! answered. Two properties are why it looks this way.
//!
//! **It sleeps on a blocking receive.** Not "wakes every fifty milliseconds to
//! check": it sleeps until something arrives. At idle the thread never wakes.
//!
//! **The window is never on this thread.** Whatever a plugin does here —
//! including a slow `git` on a cold cache — the window keeps drawing the last
//! snapshot it was given.

use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::unbounded;

use crate::plugin::clock::{Clock, SystemClock};
use crate::plugin::envelope::{Envelope, EventId, Health, Update};
use crate::plugin::handle::{PluginHandle, Stats};
use crate::plugin::port::Port;
use crate::plugin::watchdog::Watchdog;
use crate::plugin::Event;
use crate::ui::limits;

pub fn spawn<P>(id: impl Into<String>, port: P, deadline: Duration) -> PluginHandle
where
    P: Port + 'static,
{
    spawn_with_clock(id, port, deadline, Arc::new(SystemClock))
}

pub fn spawn_with_clock<P>(
    id: impl Into<String>,
    port: P,
    deadline: Duration,
    clock: Arc<dyn Clock>,
) -> PluginHandle
where
    P: Port + 'static,
{
    let id = id.into();
    let runtime = port.runtime_name();
    let (to_plugin, from_host) = channel::<(EventId, Instant, Event)>();
    let (to_host, from_plugin) = unbounded::<Envelope>();

    let stats = Arc::new(Stats::default());
    let interrupter = port.interrupter();

    // The watchdog reports a hang itself, so the window learns about it by the
    // same route as about everything else.
    let watchdog = {
        let to_host = to_host.clone();
        Watchdog::spawn(&id, deadline, interrupter, clock, move || {
            let _ = to_host.unbounded_send(Envelope::new(
                Update::Health(Health::Unresponsive),
                None,
                0,
            ));
        })
    };

    {
        let stats = Arc::clone(&stats);
        let watchdog = Arc::clone(&watchdog);
        let replay = to_plugin.clone();
        let mut port = port;
        std::thread::Builder::new()
            .name(format!("molf-plugin-{id}"))
            .spawn(move || {
                let mut crashes = 0u32;
                while let Ok((event_id, _sent_at, event)) = from_host.recv() {
                    let call_no = stats.calls.fetch_add(1, Ordering::Relaxed) + 1;
                    let started = Instant::now();
                    watchdog.call_started(call_no, started);
                    let result = port.call(&event);
                    watchdog.call_finished();
                    let call_micros = started.elapsed().as_micros() as u64;
                    stats.last_call_micros.store(call_micros, Ordering::Relaxed);

                    let send = |update: Update| {
                        let _ = to_host.unbounded_send(Envelope::new(
                            update,
                            Some(event_id),
                            call_micros,
                        ));
                    };

                    match result {
                        Ok(answer) => {
                            if let Err(e) = crate::ui::validate_panel(&answer.panel) {
                                send(Update::Health(Health::Misbehaved { what: e.to_string() }));
                                stats.pending.fetch_sub(1, Ordering::Relaxed);
                                continue;
                            }
                            crashes = 0;
                            send(Update::Health(Health::Ok));
                            for (id, value) in answer.set_inputs {
                                send(Update::SetInput { id, value });
                            }
                            for (text, tone) in answer.notices {
                                send(Update::Notify { text, tone });
                            }
                            send(Update::Panel(Arc::new(answer.panel)));
                            if let Some(status) = answer.status {
                                send(Update::Status(status));
                            }
                            stats.effects_run.fetch_add(answer.calls.len() as u64, Ordering::Relaxed);
                        }
                        Err(err) => {
                            crashes += 1;
                            let what = err.to_string();
                            if crashes >= limits::CRASHES_BEFORE_GIVING_UP {
                                send(Update::Health(Health::GaveUp { after: what }));
                                stats.pending.fetch_sub(1, Ordering::Relaxed);
                                break;
                            }
                            match port.restart() {
                                Ok(()) => {
                                    send(Update::Health(Health::Restarted {
                                        after: what,
                                        count: crashes,
                                    }));
                                    // A revived plugin remembers nothing — and
                                    // should not: state that survived a crash
                                    // would carry on with the data that caused
                                    // it.
                                    stats.pending.fetch_add(1, Ordering::Relaxed);
                                    let _ = replay.send((event_id, Instant::now(), Event::Activate));
                                }
                                Err(e) => {
                                    send(Update::Health(Health::GaveUp { after: e.to_string() }));
                                    stats.pending.fetch_sub(1, Ordering::Relaxed);
                                    break;
                                }
                            }
                        }
                    }
                    stats.pending.fetch_sub(1, Ordering::Relaxed);
                }
                watchdog.stop();
            })
            .expect("plugin thread");
    }

    PluginHandle::new(id, runtime, to_plugin, from_plugin, stats, watchdog)
}
