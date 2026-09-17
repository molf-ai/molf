//! The same plugin, but written the way an author wants to write it: std::fs
//! for its data folder, std::time for backoff. Target wasm32-wasip1 — this is
//! what the module then demands of the host.
use std::io::Write;

#[no_mangle]
pub extern "C" fn work() -> u64 {
    let mut acc = 0u64;
    if let Ok(s) = std::fs::read_to_string("/data/state.json") {
        acc += s.len() as u64;
    }
    if let Ok(mut f) = std::fs::File::create("/data/state.json") {
        let _ = f.write_all(b"{}");
    }
    if let Ok(rd) = std::fs::read_dir("/data") {
        acc += rd.count() as u64;
    }
    acc += std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(v) = std::env::var("EDITOR") {
        acc += v.len() as u64;
    }
    println!("plugin says hello");
    acc
}
