//! Variant 5: the shape every reference actually ships — the full fsync ritual,
//! but on a background thread behind a debounce.
//!
//! The other four variants answer "what does one write cost". This one answers
//! the question that follows: *the interface never waits for a write*, so the
//! cost that matters is what the foreground thread pays (a channel send) and
//! how much the debounce can lose when the process is killed.
//!
//! Debounce with a ceiling, the way orca does it: coalesce a burst, but never
//! postpone past MAX_WAIT — otherwise a continuous drag defers the write
//! forever, which is exactly the case where losing it hurts most.

use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{RecvTimeoutError, channel},
    thread,
    time::{Duration, Instant},
};

use state_model::{AppState, mutate, print_percentiles, sample_state};

/// Coalesce a burst of changes...
fn debounce() -> Duration {
    Duration::from_millis(env_ms("MOLF_DEBOUNCE_MS", 200))
}

/// ...but never postpone past this. The measurement says this ceiling — not
/// the debounce — is the real setting: while a drag keeps producing changes,
/// the debounce never fires, so everything the user did since the last write
/// is what the ceiling decides to risk.
fn max_wait() -> Duration {
    Duration::from_millis(env_ms("MOLF_MAX_WAIT_MS", 1000))
}

fn env_ms(name: &str, fallback: u64) -> u64 {
    std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(fallback)
}

fn write_state(dir: &Path, state: &AppState, log: &mut File) -> Result<(), String> {
    let bytes = serde_json::to_vec(state).map_err(|e| e.to_string())?;
    let _ = log.write_all(format!("S {}\n", state.generation).as_bytes());

    let tmp = dir.join("state.json.tmp");
    let dst = dir.join("state.json");
    let mut file = File::create(&tmp).map_err(|e| e.to_string())?;
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
    File::open(dir).map_err(|e| e.to_string())?.sync_all().map_err(|e| e.to_string())?;

    let _ = log.write_all(format!("D {}\n", state.generation).as_bytes());
    Ok(())
}

/// The writer thread: takes snapshots, writes the newest one it has when the
/// burst stops or the ceiling is reached.
fn spawn_writer(dir: PathBuf) -> std::sync::mpsc::Sender<AppState> {
    let (sender, receiver) = channel::<AppState>();

    thread::spawn(move || {
        let mut log = File::create(dir.join("wlog")).expect("wlog");
        let (debounce, max_wait) = (debounce(), max_wait());
        let mut pending: Option<AppState> = None;
        let mut first_deferred: Option<Instant> = None;
        // The first write does not wait for anything. Without this the opening
        // seconds of a session are protected by nothing at all: measured, five
        // kills out of thirty found no state file whatsoever.
        let mut written_once = false;

        loop {
            let timeout = match (&pending, first_deferred) {
                (Some(_), Some(since)) => {
                    let waited = since.elapsed();
                    if waited >= max_wait {
                        Duration::ZERO
                    } else {
                        debounce.min(max_wait - waited)
                    }
                }
                _ => Duration::from_secs(3600),
            };

            match receiver.recv_timeout(timeout) {
                Ok(state) => {
                    if !written_once {
                        let _ = write_state(&dir, &state, &mut log);
                        written_once = true;
                        continue;
                    }
                    first_deferred.get_or_insert_with(Instant::now);
                    pending = Some(state);
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(state) = pending.take() {
                        let _ = write_state(&dir, &state, &mut log);
                        first_deferred = None;
                    }
                }
                // The application is gone; nothing left to write for.
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });

    sender
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: v5_debounced <writer|bench-latency|check> <dir>");
        std::process::exit(2);
    }
    let dir = PathBuf::from(&args[2]);
    fs::create_dir_all(&dir).expect("dir");

    // Restoring is the other half of writing, and it has its own failure modes:
    // no file yet (first run), a file from a future version, a file that was
    // half-written by a build that crashed. Only the first is handled here —
    // the rest are open questions in log.md.
    let restored = fs::read(dir.join("state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<AppState>(&bytes).ok());

    match args[1].as_str() {
        // What the foreground pays per change: clone the state and hand it over.
        "bench-latency" => {
            let sender = spawn_writer(dir.clone());
            let mut state = sample_state();
            let mut durations = Vec::with_capacity(1000);
            for _ in 0..1000 {
                let started = Instant::now();
                mutate(&mut state);
                sender.send(state.clone()).expect("send");
                durations.push(started.elapsed());
                // A drag produces a change every few milliseconds.
                thread::sleep(Duration::from_millis(5));
            }
            print_percentiles("foreground_per_change", &mut durations);
        }
        // Mutate as fast as a drag does, forever, until killed.
        //
        // The foreground also records where it got to, so the kill test can
        // measure the real question: not "is the file intact" but "how much of
        // the user's work is missing from it".
        "writer" => {
            let sender = spawn_writer(dir.clone());
            let mut done = File::create(dir.join("mlog")).expect("mlog");
            // Continue from where the last run stopped, the way a workspace
            // comes back with its tabs rather than starting empty.
            let mut state = restored.unwrap_or_else(sample_state);
            loop {
                mutate(&mut state);
                if state.generation % 20 == 0 {
                    let _ = done.write_all(format!("M {}\n", state.generation).as_bytes());
                }
                if sender.send(state.clone()).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        "check" => match fs::read(dir.join("state.json")) {
            Ok(bytes) => match serde_json::from_slice::<AppState>(&bytes) {
                Ok(state) => println!("OK {}", state.generation),
                Err(error) => println!("CORRUPT {error}"),
            },
            Err(error) => println!("MISSING {error}"),
        },
        other => {
            eprintln!("unknown command {other}");
            std::process::exit(2);
        }
    }
}
