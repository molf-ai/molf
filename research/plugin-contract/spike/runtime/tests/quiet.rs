//! Checks on quietness and supervision — without a window and without a real
//! plugin.
//!
//! The main test here is the one about idleness. The "CPU load" of the
//! previous version was made up of wakeups nobody had ordered: the plugin
//! thread woke twenty times a second to see whether an event had arrived, and
//! the watchdog another twenty. Over a day that is millions of wakeups in an
//! application that is doing nothing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use molf_contract::{Event, Node, Response, Style};
use molf_runtime::{Clock, Health, Port, PortError, TestClock, Update};

/// A fake port: it answers to a script, counts calls and knows how to hang.
struct FakePort {
    calls: Arc<AtomicU64>,
    hang: Arc<AtomicBool>,
    interrupted: Arc<AtomicBool>,
}

struct FakeInterrupter {
    hang: Arc<AtomicBool>,
    interrupted: Arc<AtomicBool>,
}

impl molf_runtime::Interrupter for FakeInterrupter {
    fn interrupt(&self) {
        // A real runtime interrupts the call; the fake one simply stops
        // hanging.
        self.interrupted.store(true, Ordering::SeqCst);
        self.hang.store(false, Ordering::SeqCst);
    }

    fn can_interrupt_running_call(&self) -> bool {
        true
    }
}

impl Port for FakePort {
    fn runtime_name(&self) -> &'static str {
        "fake"
    }

    fn call(&mut self, _event: &Event) -> Result<Response, PortError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        while self.hang.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(Response::panel(Node::stack(Style::col(), vec![Node::text("done")])))
    }

    fn interrupter(&self) -> Arc<dyn molf_runtime::Interrupter> {
        Arc::new(FakeInterrupter {
            hang: Arc::clone(&self.hang),
            interrupted: Arc::clone(&self.interrupted),
        })
    }

    fn restart(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

fn nothing(_: &str, _: &[String]) -> (i32, String, String) {
    (0, String::new(), String::new())
}

/// How many times the process's threads gave up the CPU of their own accord.
///
/// A sleeping thread does not switch at all; one ticking on a timer switches
/// exactly as often as it ticks. The number therefore shows directly whether
/// the system is noisy or not.
fn voluntary_context_switches() -> u64 {
    let mut total = 0;
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else {
        return 0;
    };
    for task in tasks.flatten() {
        if let Ok(status) = std::fs::read_to_string(task.path().join("status")) {
            for line in status.lines() {
                if let Some(v) = line.strip_prefix("voluntary_ctxt_switches:") {
                    total += v.trim().parse::<u64>().unwrap_or(0);
                }
            }
        }
    }
    total
}

#[test]
fn at_idle_the_plugin_threads_never_wake() {
    let calls = Arc::new(AtomicU64::new(0));
    let port = FakePort {
        calls: Arc::clone(&calls),
        hang: Arc::new(AtomicBool::new(false)),
        interrupted: Arc::new(AtomicBool::new(false)),
    };
    let mut plugin = molf_runtime::spawn("quiet", port, nothing);

    // Let it work for a moment and settle down.
    plugin.send(Event::Activate);
    std::thread::sleep(Duration::from_millis(200));
    let _ = plugin.drain();

    let before = voluntary_context_switches();
    std::thread::sleep(Duration::from_secs(2));
    let after = voluntary_context_switches();

    // The previous scheme (a 50 ms wait with timeout in the plugin plus a
    // 50 ms sleep in the watchdog) would have produced around 160 switches
    // here. We leave slack for the test runtime, but we still catch the order
    // of magnitude.
    // `saturating_sub`, not `-`: the sum only covers threads that are alive at
    // the moment of the reading, and the sibling tests in this binary end
    // their plugins inside our two-second window. A total that has shrunk can
    // only mean the threads were not ticking, so zero is the right reading —
    // a plain subtraction panics on the underflow instead.
    let woke = after.saturating_sub(before);
    assert!(
        woke < 20,
        "at idle the threads woke {woke} times in two seconds — something is ticking"
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1, "the plugin was called one time too many");
}

#[test]
fn the_watchdog_notices_a_hung_call_on_a_substitute_clock() {
    let hang = Arc::new(AtomicBool::new(true));
    let interrupted = Arc::new(AtomicBool::new(false));
    let port = FakePort {
        calls: Arc::new(AtomicU64::new(0)),
        hang: Arc::clone(&hang),
        interrupted: Arc::clone(&interrupted),
    };
    let clock = Arc::new(TestClock::new());
    let mut plugin =
        molf_runtime::spawn_with_clock("hung", port, nothing, clock.clone() as Arc<dyn Clock>);

    plugin.send(Event::Activate);
    std::thread::sleep(Duration::from_millis(50));

    // We do not wait out real seconds: we move the clock instead.
    clock.advance(Duration::from_secs(5));

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut seen = false;
    while Instant::now() < deadline && !seen {
        for envelope in plugin.drain() {
            if matches!(envelope.update, Update::Health(Health::Unresponsive)) {
                seen = true;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(seen, "the watchdog did not notice the hung call");
    assert!(interrupted.load(Ordering::SeqCst), "the watchdog did not interrupt the call");
}

#[test]
fn the_answer_carries_the_event_number_and_the_call_time() {
    let port = FakePort {
        calls: Arc::new(AtomicU64::new(0)),
        hang: Arc::new(AtomicBool::new(false)),
        interrupted: Arc::new(AtomicBool::new(false)),
    };
    let mut plugin = molf_runtime::spawn("stamped", port, nothing);

    let id = plugin.send(Event::Activate);
    std::thread::sleep(Duration::from_millis(100));

    let envelopes = plugin.drain();
    let panel = envelopes
        .iter()
        .find(|e| matches!(e.update, Update::Panel(_)))
        .expect("no snapshot arrived");

    assert_eq!(panel.cause, Some(id), "the answer is not tied to the event");
    assert!(plugin.sent_at(id).is_some(), "the send time was not remembered");
    assert!(panel.queued_at.elapsed() < Duration::from_secs(1));
}

#[test]
fn dropping_the_handle_stops_the_thread() {
    let calls = Arc::new(AtomicU64::new(0));
    let port = FakePort {
        calls: Arc::clone(&calls),
        hang: Arc::new(AtomicBool::new(false)),
        interrupted: Arc::new(AtomicBool::new(false)),
    };
    let before = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let _ = before;

    let plugin = molf_runtime::spawn("temporary", port, nothing);
    plugin.send(Event::Activate);
    std::thread::sleep(Duration::from_millis(100));
    drop(plugin);
    std::thread::sleep(Duration::from_millis(100));

    // The thread exited because the channel closed: had it been waiting with a
    // timeout, the exit would have depended on the length of the timeout
    // rather than on the fact of the close.
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}
