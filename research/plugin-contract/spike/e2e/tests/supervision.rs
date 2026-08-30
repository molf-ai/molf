//! What happens when a plugin hangs.
//!
//! This is where the spike answers a question that cannot be settled by taste:
//! the two runtimes limit a hung guest **differently**, and the difference is
//! visible to the human. One of them has interruption from outside, the other
//! only has the instruction budget handed out before the call began.

use std::time::{Duration, Instant};

use molf_contract::Event;
use molf_e2e::*;
use molf_runtime::{Health, Port, Update};
use molf_port_wasmi::WasmiPort;
use molf_port_wasmtime::WasmtimePort;

fn nothing(_: &str, _: &[String]) -> (i32, String, String) {
    (0, String::new(), String::new())
}

/// Accumulate health states and wait for the one we want.
///
/// Accumulate rather than catch them one at a time: "unresponsive" and
/// "restarted" arrive tens of microseconds apart, and naively waiting for the
/// second would throw it away along with the first. A bug in the test rather
/// than in the system — but it looked like interruption failing.
struct Watch {
    seen: Vec<(Health, Duration)>,
    started: Instant,
}

impl Watch {
    fn new() -> Self {
        Self { seen: Vec::new(), started: Instant::now() }
    }

    fn until(
        &mut self,
        plugin: &mut molf_runtime::PluginHandle,
        timeout: Duration,
        mut pred: impl FnMut(&Health) -> bool,
    ) -> Option<(Health, Duration)> {
        if let Some(found) = self.seen.iter().find(|(h, _)| pred(h)) {
            return Some(found.clone());
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            for envelope in plugin.drain() {
            let update = envelope.update;
                if let Update::Health(h) = update {
                    self.seen.push((h, self.started.elapsed()));
                }
            }
            if let Some(found) = self.seen.iter().find(|(h, _)| pred(h)) {
                return Some(found.clone());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }
}

#[test]
fn a_hung_plugin_does_not_get_in_the_way_of_reading_the_snapshot() {
    // The main check. The plugin has gone into an infinite loop; meanwhile
    // the window draws a thousand frames — and not one of them waits for it.
    let port = WasmtimePort::load(&hang_wasm()).unwrap();
    let mut plugin = molf_runtime::spawn("hang", port, nothing);
    plugin.send(Event::Activate);
    std::thread::sleep(Duration::from_millis(100));

    // The plugin is stuck in an infinite loop; reading the snapshot is not
    // blocked for a moment by that — the window carries on drawing the
    // previous state.
    let started = Instant::now();
    for _ in 0..1000 {
        let _ = plugin.drain();
    }
    let per_frame = started.elapsed() / 1000;

    assert!(
        per_frame < Duration::from_micros(50),
        "reading has come to depend on the plugin: {per_frame:?} per frame"
    );
}

#[test]
fn wasmtime_interrupts_a_hung_guest_from_outside() {
    let port = WasmtimePort::load(&hang_wasm()).unwrap();
    let interrupter = port.interrupter();
    assert!(
        interrupter.can_interrupt_running_call(),
        "wasmtime is supposed to have interruption from outside"
    );

    let mut plugin = molf_runtime::spawn("hang", port, nothing);
    plugin.send(Event::Activate);

    let mut watch = Watch::new();
    let (health, took) = watch
        .until(&mut plugin, Duration::from_secs(20), |h| {
            matches!(h, Health::Unresponsive)
        })
        .expect("the watchdog did not notice the hung plugin");
    assert_eq!(health, Health::Unresponsive);
    println!("wasmtime: marked \"unresponsive\" in {took:?}");

    // And right after the mark the plugin really does stop: the call traps
    // and the plugin is brought back up. Without interruption from outside
    // this would not have happened.
    let (health, took) = watch
        .until(&mut plugin, Duration::from_secs(20), |h| {
            matches!(h, Health::Restarted { .. } | Health::GaveUp { .. })
        })
        .expect("the hung plugin was never stopped");
    println!("wasmtime: stopped and handled in {took:?} after the mark: {health:?}");
}

#[test]
fn wasmi_limits_by_fuel_alone() {
    let port = WasmiPort::load(&hang_wasm()).unwrap();
    let interrupter = port.interrupter();
    assert!(
        !interrupter.can_interrupt_running_call(),
        "wasmi has no interruption from outside — if it has grown one, that changes the supervision architecture"
    );

    let mut plugin = molf_runtime::spawn("hang", port, nothing);
    let started = Instant::now();
    plugin.send(Event::Activate);

    let (health, took) = Watch::new()
        .until(&mut plugin, Duration::from_secs(60), |h| {
            matches!(h, Health::Restarted { .. } | Health::GaveUp { .. })
        })
        .expect("the fuel did not run out within a minute");
    println!(
        "wasmi: the hung guest was stopped by fuel in {took:?} (total {:?}): {health:?}",
        started.elapsed()
    );
}

#[test]
fn after_three_crashes_the_plugin_is_switched_off() {
    // The numbers come from VSCode: three crashes and from there on a human
    // is needed. An endless restart loop is worse than a plugin honestly
    // switched off.
    let port = WasmtimePort::load(&hang_wasm()).unwrap();
    let mut plugin = molf_runtime::spawn("hang", port, nothing);
    plugin.send(Event::Activate);

    let (health, took) = Watch::new()
        .until(&mut plugin, Duration::from_secs(60), |h| {
            matches!(h, Health::GaveUp { .. })
        })
        .expect("the plugin kept coming back up forever");
    println!("switched off after a run of crashes in {took:?}: {health:?}");
    assert!(matches!(health, Health::GaveUp { .. }));
}
