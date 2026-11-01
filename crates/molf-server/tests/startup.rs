//! How long a daemon takes to start — until its first client has the list —
//! with nothing on disk and with twenty sessions to bring back, each with
//! two thousand lines of output, and with a keyring that answers at once or
//! after a second (DM12b, DM12d). Measured, not judged: nothing here fails
//! over a number.
//!
//! `cargo test -p molf-server --test startup -- --ignored --nocapture`

mod common;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use common::*;
use molf_proto::*;
use molf_restore::{
    Key, KeyStore, Output, Record, Store,
    keys::testing::{Answer, MemoryKeys},
};

fn key() -> Key {
    Key::from_bytes(&[5; 32]).unwrap()
}

/// From the call that starts the daemon to the list in a client's hands.
fn start(records: usize, answer: Answer) -> Duration {
    let temp = temp_dir("molf-b");
    let dirs = dirs_in(temp.path());
    std::fs::create_dir_all(&dirs.config).unwrap();
    let shell = serde_json::to_string(sh()).unwrap();
    std::fs::write(dirs.daemon_file(), format!(r#"{{ "terminal": {{ "shell": {shell} }} }}"#)).unwrap();
    let store = Store::in_state_dir(&dirs.state);
    let history: Vec<u8> =
        (0..2_000).flat_map(|n| format!("\x1b[32mline {n:>5}\x1b[0m {}\r\n", "x".repeat(60)).into_bytes()).collect();
    for n in 0..records as u64 {
        let id = 0x1000 + n;
        store.write_record(&Record { order: n, cwd: Some(tmp()), written: 1_793_000_000, ..Record::new(id) }).unwrap();
        store.write_output(id, &key(), &Output { history: history.clone(), ..Output::default() }).unwrap();
    }
    let keys: Arc<dyn KeyStore> = Arc::new(MemoryKeys::new(answer));
    let started = Instant::now();
    let hub = molf_server::run_in_process_keeping(
        dirs.clone(),
        holder(),
        Box::new(molf_server::SystemAddresses),
        molf_server::Timing::default(),
        Some(keys),
    )
    .expect("daemon");
    let daemon = Daemon { hub, dirs, _temp: temp };
    let peer = connect(&daemon);
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!("no list") };
    let took = started.elapsed();
    assert_eq!(sessions.len(), records);
    took
}

#[test]
#[ignore]
fn how_long_a_start_takes() {
    let slow = || Answer::Slow(Duration::from_secs(1), Box::new(Answer::Holds(key())));
    for (what, records, answer) in [
        ("nothing on disk, keyring at once", 0, Answer::Holds(key())),
        ("nothing on disk, keyring after 1 s", 0, slow()),
        ("20 sessions, keyring at once", 20, Answer::Holds(key())),
        ("20 sessions, keyring after 1 s", 20, slow()),
    ] {
        let runs: Vec<Duration> = (0..3).map(|_| start(records, answer.clone())).collect();
        let best = runs.iter().min().unwrap();
        eprintln!("{what}: best {best:?} of {runs:?}");
    }
}
