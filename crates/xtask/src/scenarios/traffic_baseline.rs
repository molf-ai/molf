//! Live screen transport measurements; queue telemetry is tracked separately.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use molf_client::{Client, Event};
use molf_proto::{Call, CallResult, Encoding, ScreenReplica, Spawn, Update, WirePath};
use std::{fs, sync::{Arc, Mutex, atomic::Ordering}, time::{Duration, Instant}};
pub const SCENARIO: Scenario = Scenario {
    name: "traffic-baseline", source: "spec TS7/PR10", checks: "PTY bytes, codec payload and socket bytes, deltas and final screen at desktop and phone cadence",
    spec: "protocol.md acceptance 2", plan: &["attach JSON and MessagePack observers before output starts", "run flood, build, trickle and redraw workloads", "record actual bytes and verify reconstructed final screens"],
    run: Some(run), needs_app: true,
};
pub const TRAFFIC: Scenario = Scenario { name: "traffic", ..SCENARIO };
const SOON: Duration = Duration::from_secs(15);
#[derive(Default)]
struct Counts { replica: ScreenReplica, updates: u64, full: u64, rejected: u64 }
fn connect(stage: &Stage, encoding: Encoding, sink: molf_client::Sink) -> Arc<Client> {
    let (socket, hello) = molf_client::connect(&stage.dirs().runtime.join("daemon.sock"), encoding, "traffic-baseline", molf_proto::CAPABILITIES).unwrap();
    Client::start(socket, hello, sink).unwrap()
}
fn quote(text: &str) -> String { format!("'{}'", text.replace('\'', "'\\''")) }
fn run(stage: &mut Stage) {
    stage.write_config("daemon.json", PLAIN_SHELL);
    let started = stage.cli(&["spawn", "--cwd", "/tmp"]);
    stage.expect("start an isolated daemon", started.code == Some(0));
    let control = connect(stage, Encoding::MessagePack, Box::new(|_| {}));
    let workloads = [
        ("flood", "seq 1 200000", 16),
        ("build", "seq 1 4000 | sed 's/^/   Compiling crate-/'", 16),
        ("trickle", "for i in $(seq 1 40); do echo \"step $i: doing something reasonably long that wraps\"; sleep 0.05; done", 16),
        ("trickle-phone", "for i in $(seq 1 40); do echo \"step $i: doing something reasonably long that wraps\"; sleep 0.05; done", 250),
        ("redraw", "for i in $(seq 1 300); do printf '\\033[H\\033[2J'; seq 1 39 | sed \"s/^/row-$i-/\"; done", 16),
        ("redraw-phone", "for i in $(seq 1 300); do printf '\\033[H\\033[2J'; seq 1 39 | sed \"s/^/row-$i-/\"; done", 250),
    ];
    let mut results = Vec::new();
    for (name, workload, interval) in workloads {
        let gate = stage.out().join(format!("{name}.start"));
        let done = stage.out().join(format!("{name}.done"));
        let script = format!("while [ ! -f {} ]; do sleep 0.01; done; {workload}; printf '\\nTRAFFIC_COMPLETE\\n'; : > {}; exec sleep 60", quote(&gate.to_string_lossy()), quote(&done.to_string_lossy()));
        let CallResult::Spawned { session } = control.call_blocking(Call::Spawn(Spawn {
            cwd: WirePath::new(std::path::PathBuf::from("/tmp")), program: Some("/bin/sh".into()), args: vec!["-c".into(), script], cols: 120, rows: 40, home: None, name: None, colors: None, palette: None,
        }), SOON) else { stage.expect("spawn workload", false); return; };
        let mut observers = Vec::new();
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            let counts = Arc::new(Mutex::new(Counts::default()));
            let received = counts.clone();
            let client = connect(stage, encoding, Box::new(move |event| {
                if let Event::Update(Update::Screen { delta }) = event {
                    let mut counts = received.lock().unwrap();
                    counts.updates += 1;
                    counts.full += u64::from(delta.full);
                    if !counts.replica.apply(&delta) { counts.rejected += 1; }
                }
            }));
            let CallResult::Screen { screen } = client.call_blocking(Call::Attach { session: session.id, cols: 120, rows: 40, interval_ms: Some(interval), observer: true }, SOON) else { stage.expect("attach traffic observer", false); return; };
            stage.expect("initial snapshot applies", counts.lock().unwrap().replica.apply(&screen));
            observers.push((encoding, client, counts));
        }
        stage.settle(50);
        let baselines: Vec<_> = observers.iter().map(|(_, client, _)| (client.traffic.received.load(Ordering::Relaxed), client.traffic.wire_received.load(Ordering::Relaxed), client.traffic.wire_sent.load(Ordering::Relaxed))).collect();
        let started = Instant::now();
        stage.expect("release workload after both observers attach", fs::write(&gate, b"start").is_ok());
        stage.wait_until(&format!("{name} finishes producing output"), SOON, |_| done.exists());
        for (_, _, counts) in &observers {
            stage.wait_until("replica receives the final marker", SOON, |_| counts.lock().unwrap().replica.screen.rows.iter().any(|row| row.iter().map(|span| span.0.as_str()).collect::<String>().contains("TRAFFIC_COMPLETE")));
        }
        stage.settle(300);
        let elapsed = started.elapsed().as_secs_f64();
        let info = stage.session_infos().into_iter().find(|s| s.id == session.id).unwrap();
        for ((encoding, client, counts), (baseline, wire_baseline, sent_baseline)) in observers.into_iter().zip(baselines) {
            let received_payload = client.traffic.received.load(Ordering::Relaxed).saturating_sub(baseline);
            let received_wire = client.traffic.wire_received.load(Ordering::Relaxed).saturating_sub(wire_baseline);
            let sent_wire = client.traffic.wire_sent.load(Ordering::Relaxed).saturating_sub(sent_baseline);
            stage.expect("transport includes framing beyond encoded payload", received_wire > received_payload);
            stage.expect("setup includes the HTTP upgrade and initial snapshot", wire_baseline > baseline && sent_baseline > 0);
            stage.expect("server advertises connection counters", client.hello.capabilities.iter().any(|c| c == "connection.stats"));
            let CallResult::ConnectionStats { pending_messages, high_water_messages } = client.call_blocking(Call::ConnectionStats, SOON) else { stage.expect("read connection counters", false); return; };
            let counts = counts.lock().unwrap();
            stage.expect("every streamed delta applied without resync", counts.rejected == 0 && counts.updates > 0);
            results.push(serde_json::json!({"workload":name,"encoding":encoding.name(),"interval_ms":interval,"cols":120,"rows":40,"pty_bytes":info.bytes,"received_encoded_payload_bytes":received_payload,"received_wire_bytes":received_wire,"sent_wire_bytes":sent_wire,"initial_and_setup_received_wire_bytes":wire_baseline,"initial_and_setup_sent_wire_bytes":sent_baseline,"initial_and_setup_encoded_payload_bytes":baseline,"updates":counts.updates,"full_updates":counts.full,"rejected_deltas":counts.rejected,"elapsed_seconds":elapsed,"outbox_pending_messages":pending_messages,"outbox_high_water_messages":high_water_messages}));
            drop(counts);
            let _ = client.call_blocking(Call::Detach { session: session.id }, SOON);
        }
        stage.expect("remove completed fixture session", matches!(control.call_blocking(Call::Kill { session: session.id, expected_incarnation: Some(session.incarnation) }, SOON), CallResult::Ok));
    }
    let report = serde_json::json!({"schema":2,"scope":"Actual encoded payload and socket bytes (including WebSocket framing). HTTP upgrade and setup are recorded separately and excluded from measured output. Socket counters include read-ahead and control frames. Outbox lifetime counters include setup and an in-flight message and exclude screens, which coalesce outside the queue. Stats are sampled after measuring payload and are excluded from that measurement. Two observer codecs share each PTY workload.","measurements":results});
    stage.expect("write traffic measurements", fs::write(stage.out().join("traffic.json"), serde_json::to_vec_pretty(&report).unwrap()).is_ok());
}
