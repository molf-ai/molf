//! Measurements. Run them like this:
//!
//! ```sh
//! cargo test --release -p molf-e2e --test measure -- --nocapture --test-threads=1
//! ```
//!
//! The numbers go into `measurements.md` together with the date and the
//! machine. Without a way to reproduce it, a number means nothing a month
//! later.

use std::time::{Duration, Instant};

use molf_contract::Event;
use molf_e2e::*;
use molf_runtime::{Port, Update};
use molf_port_wasmi::WasmiPort;
use molf_port_wasmtime::WasmtimePort;

fn nothing(_: &str, _: &[String]) -> (i32, String, String) {
    (0, String::new(), String::new())
}

#[test]
fn cold_start_and_round_trip() {
    for name in ["wasmtime", "wasmi"] {
        // Cold start: loading the module and instantiating it.
        let started = Instant::now();
        let mut port: Box<dyn Port> = match name {
            "wasmi" => Box::new(WasmiPort::load(&git_plugin_wasm()).unwrap()),
            _ => Box::new(WasmtimePort::load(&git_plugin_wasm()).unwrap()),
        };
        let cold = started.elapsed();

        // The round trip: the event went out, the answer came back. Without
        // running git, so that we measure the transport and not the disk.
        let event = Event::Select { list: "commits".into(), row: None };
        let _ = port.call(&event);
        let started = Instant::now();
        const N: u32 = 200;
        for _ in 0..N {
            let _ = port.call(&event);
        }
        let round = started.elapsed() / N;

        println!("{name}: cold start {cold:?}, round trip {round:?}");
    }
}

#[test]
fn snapshot_size_of_a_real_panel() {
    let port = WasmtimePort::load(&git_plugin_wasm()).unwrap();
    let mut plugin = molf_runtime::spawn("git", port, runner());
    let panel = activate(&mut plugin);

    let bytes = serde_json::to_vec(panel.as_ref()).unwrap().len();
    let nodes = count_nodes(&panel);
    let changes = find_list(&panel, "changes").map(|r| r.len()).unwrap_or(0);
    let staged = find_list(&panel, "staged").map(|r| r.len()).unwrap_or(0);
    let commits = find_list(&panel, "commits").map(|r| r.len()).unwrap_or(0);

    println!(
        "panel: {nodes} nodes, {bytes} B (cap {}), rows: staged {staged}, changes {changes}, history {commits}",
        molf_contract::limits::MAX_MESSAGE_BYTES
    );
    println!(
        "  headroom to the cap: {:.0}%",
        100.0 - bytes as f64 / molf_contract::limits::MAX_MESSAGE_BYTES as f64 * 100.0
    );
}

#[test]
fn a_full_action_pass_with_a_git_run() {
    // How long a real action takes end to end: event → plugin → git run →
    // parsing → a new snapshot.
    let port = WasmtimePort::load(&git_plugin_wasm()).unwrap();
    let mut plugin = molf_runtime::spawn("git", port, runner());
    let _ = activate(&mut plugin);

    let started = Instant::now();
    plugin.send(Event::Action { id: "refresh".into(), inputs: vec![] });
    let mut panels = 0;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && panels < 3 {
        for envelope in plugin.drain() {
            let update = envelope.update;
            if matches!(update, Update::Panel(_)) {
                panels += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    println!(
        "panel refresh: {panels} snapshots in {:?} (three git commands and three rebuilds)",
        started.elapsed()
    );
}
