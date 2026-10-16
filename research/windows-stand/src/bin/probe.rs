//! Starts GPUI's a11y example beside this file and reads its window through
//! UI Automation with xa11y, as a layer-3 test will: the tree must name the
//! example's buttons. Must run in the desktop session (the stand's bridge):
//! from Session 0 there is no window to find. Exits 0 when all of it held.

use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn main() {
    let dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let specs = Command::new(dir.join("specs.exe")).output().expect("specs.exe runs");
    let said = String::from_utf8_lossy(&specs.stdout);
    println!("{}", said.trim());
    // Measured on the stand: DXGI reports the Basic Render Driver — WARP,
    // vendor 0x1414 — without DXGI_ADAPTER_FLAG_SOFTWARE, so GPUI's
    // `is_software_emulated` is false on it; the name is what says WARP.
    if !said.contains("Microsoft Basic Render Driver") {
        eprintln!("probe: GPUI did not draw on WARP; stderr:\n{}", String::from_utf8_lossy(&specs.stderr));
        std::process::exit(1);
    }

    let mut example = Command::new(dir.join("a11y.exe")).stdout(Stdio::null()).spawn().expect("a11y.exe starts");
    let result = (|| -> Result<(), String> {
        let provider = xa11y::provider().map_err(|e| format!("no UIA provider: {e}"))?;
        let app = xa11y::App::by_pid_with(provider, example.id(), Duration::from_secs(60))
            .map_err(|e| format!("the example never showed up in UIA: {e}"))?;
        let started = Instant::now();
        loop {
            let dump = app.dump(None).map_err(|e| format!("the tree could not be read: {e}"))?;
            if dump.to_lowercase().contains("button") {
                println!("{dump}");
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(30) {
                return Err(format!("no button in the tree:\n{dump}"));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    })();
    let _ = example.kill();
    let _ = example.wait();
    if let Err(error) = result {
        eprintln!("probe: {error}");
        std::process::exit(1);
    }
    println!("probe: GPUI on WARP, its tree through UIA");
}
