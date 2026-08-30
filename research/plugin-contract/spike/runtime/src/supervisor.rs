//! The plugin thread: the only place where a plugin does anything.
//!
//! The loop is simple: take an event, call the plugin, hand back the answer,
//! carry out its requests. Nothing else happens on this thread.
//!
//! Two properties are the reason it looks the way it does.
//!
//! **It sleeps on a blocking receive.** It does not "wake up every fifty
//! milliseconds to see whether anything has arrived" — it simply sleeps until
//! something does. At idle the thread never wakes up once; it is stopped by
//! closing the channel.
//!
//! **Events and answers to requests share one queue.** A separate queue for
//! answers would require polling two channels at once, which means timer
//! wakeups all over again. The ordering in a single queue is the natural one:
//! the answer from a program that was run queues up behind whatever the human
//! managed to press.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use futures::channel::mpsc::unbounded;
use molf_contract::{Effect, Event, limits};

use crate::clock::{Clock, SystemClock};
use crate::envelope::{Envelope, EventId, Health, Update};
use crate::handle::{PluginHandle, Stats};
use crate::port::Port;
use crate::watchdog::Watchdog;

/// Start a plugin: an execution thread, a watchdog and two queues.
pub fn spawn<P, R>(id: impl Into<String>, port: P, run_effect: R) -> PluginHandle
where
    P: Port + 'static,
    R: FnMut(&str, &[String]) -> (i32, String, String) + Send + 'static,
{
    spawn_with_clock(id, port, run_effect, Arc::new(SystemClock))
}

/// The same, but with a substitute clock — so that the watchdog can be
/// checked without waiting out real seconds.
pub fn spawn_with_clock<P, R>(
    id: impl Into<String>,
    port: P,
    mut run_effect: R,
    clock: Arc<dyn Clock>,
) -> PluginHandle
where
    P: Port + 'static,
    R: FnMut(&str, &[String]) -> (i32, String, String) + Send + 'static,
{
    let id = id.into();
    let runtime = port.runtime_name();
    let (to_plugin, from_host) = channel::<(EventId, Instant, Event)>();
    let (to_host, from_plugin) = unbounded::<Envelope>();

    let stats = Arc::new(Stats::default());
    let interrupter = port.interrupter();

    // The watchdog reports a hang on its own — the window learns about it by
    // the same route as about everything else.
    let watchdog = {
        let to_host = to_host.clone();
        Watchdog::spawn(
            &id,
            Duration::from_millis(limits::UNRESPONSIVE_MS),
            interrupter,
            clock,
            move || {
                let _ = to_host.unbounded_send(Envelope::new(
                    Update::Health(Health::Unresponsive),
                    None,
                    0,
                ));
            },
        )
    };

    {
        let stats = Arc::clone(&stats);
        let watchdog = Arc::clone(&watchdog);
        let effects_tx = to_plugin.clone();
        let mut port = port;
        std::thread::Builder::new()
            .name(format!("molf-plugin-{id}"))
            .spawn(move || {
                let mut crashes = 0u32;
                // The receive is blocking: while there are no events, the
                // thread sleeps. An error means the handle was dropped, so we
                // leave.
                while let Ok((event_id, sent_at, event)) = from_host.recv() {
                    let _ = sent_at;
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
                        Ok(response) => {
                            if let Err(e) = molf_contract::validate(&response) {
                                send(Update::Health(Health::Misbehaved { what: e.to_string() }));
                                stats.pending.fetch_sub(1, Ordering::Relaxed);
                                continue;
                            }
                            crashes = 0;
                            send(Update::Health(Health::Ok));
                            if let Some(panel) = response.panel {
                                send(Update::Panel(Arc::new(panel)));
                            }
                            if let Some(status) = response.status {
                                send(Update::Status(status));
                            }
                            for effect in response.effects {
                                match effect {
                                    Effect::Run { call, program, args } => {
                                        stats.effects_run.fetch_add(1, Ordering::Relaxed);
                                        let (code, stdout, stderr) = run_effect(&program, &args);
                                        // The answer is an event just like a
                                        // human's press, and it joins the
                                        // same queue.
                                        stats.pending.fetch_add(1, Ordering::Relaxed);
                                        let _ = effects_tx.send((
                                            event_id,
                                            Instant::now(),
                                            Event::ProcessDone { call, code, stdout, stderr },
                                        ));
                                    }
                                    Effect::SetInput { id, value } => {
                                        send(Update::SetInput { id, value })
                                    }
                                    Effect::Notify { text, tone } => {
                                        send(Update::Notify { text, tone })
                                    }
                                }
                            }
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
                                    // A revived plugin remembers nothing —
                                    // and should not: state that survived a
                                    // crash would carry on working with the
                                    // very data that caused the crash.
                                    stats.pending.fetch_add(1, Ordering::Relaxed);
                                    let _ = effects_tx.send((event_id, Instant::now(), Event::Activate));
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
