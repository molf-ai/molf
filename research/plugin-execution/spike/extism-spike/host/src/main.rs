use extism::*;
use std::time::Instant;

host_fn!(process_start(user_data: (); cmd: String) -> String {
    // A host function in extism is a plain sync Rust fn. It CAN block --
    // and while it blocks, the wasm instance is held and unusable.
    if cmd == "SLEEP100" {
        std::thread::sleep(std::time::Duration::from_millis(100));
        return Ok("slept 100ms inside the import".to_string());
    }
    Ok(format!("op-42 for {cmd}"))
});

fn manifest(wasm: &str) -> Manifest {
    Manifest::new([Wasm::file(wasm)])
        .with_allowed_host("example.com")
        .with_allowed_host("*.rust-lang.org")
        .with_config_key("greeting", "hello")
        .with_memory_max(1024) // pages of 64 KiB = 64 MiB
        .with_timeout(std::time::Duration::from_millis(1000))
}

fn main() -> anyhow::Result<()> {
    let wasm = std::env::args().nth(1).unwrap();
    let dir = std::env::args().nth(2).unwrap();

    let m = manifest(&wasm).with_allowed_path(dir.clone(), "/data");

    let t = Instant::now();
    let mut p = PluginBuilder::new(m.clone())
        .with_wasi(true)
        .with_function("process_start", [PTR], [PTR], UserData::new(()), process_start)
        .build()?;
    println!("[build] instantiate: {:?}", t.elapsed());

    // --- 1. call latency: trivial echo
    let mut best = std::time::Duration::from_secs(9);
    let mut total = std::time::Duration::ZERO;
    let n = 2000;
    for _ in 0..n {
        let t = Instant::now();
        let out = p.call::<&str, &str>("echo", "ping")?;
        let d = t.elapsed();
        assert_eq!(out, "ping");
        if d < best { best = d; }
        total += d;
    }
    println!("[echo]  n={n} best={best:?} mean={:?}", total / n);

    // --- 2. render a 21-node panel as JSON
    let mut total = std::time::Duration::ZERO;
    for _ in 0..1000 {
        let t = Instant::now();
        let out = p.call::<&str, &str>("render", "")?;
        total += t.elapsed();
        std::hint::black_box(out);
    }
    let out = p.call::<&str, &str>("render", "")?;
    println!("[render] mean={:?} bytes={}", total / 1000, out.len());

    // --- 3. host function round trip
    let mut total = std::time::Duration::ZERO;
    for _ in 0..2000 {
        let t = Instant::now();
        let out = p.call::<&str, &str>("call_host", "git status")?;
        total += t.elapsed();
        std::hint::black_box(out);
    }
    println!("[host_fn] mean={:?} -> {}", total / 2000,
             p.call::<&str, &str>("call_host", "git status")?);

    // --- 4. config
    println!("[config] {}", p.call::<&str, &str>("read_config", "greeting")?);

    // --- 5. filesystem through allowed_paths
    match p.call::<&str, &str>("touch_file", "/data/probe.txt") {
        Ok(v) => println!("[fs] ok: {v}"),
        Err(e) => println!("[fs] ERR: {e}"),
    }

    let nthreads = || std::fs::read_dir("/proc/self/task").map(|d| d.count()).unwrap_or(0);
    println!("[threads] extism host after a WASI file op: {}", nthreads());

    // --- 6. http_request, allowed and denied
    let t = Instant::now();
    match p.call::<&str, &str>("fetch", "https://example.com/") {
        Ok(v) => println!("[http allowed] {v} in {:?}", t.elapsed()),
        Err(e) => println!("[http allowed] ERR {e} in {:?}", t.elapsed()),
    }
    match p.call::<&str, &str>("fetch", "https://crates.io/") {
        Ok(v) => println!("[http denied ] UNEXPECTED OK {v}"),
        Err(e) => println!("[http denied ] {e}"),
    }

    // does the allowlist constrain the SCHEME? (molf D44 wants https-only)
    match p.call::<&str, &str>("fetch", "http://example.com/") {
        Ok(v) => println!("[http PLAINTEXT] allowed by an allowlist of hosts: {v}"),
        Err(_) => println!("[http PLAINTEXT] refused"),
    }
    // does a host glob leak into a neighbouring domain?
    match p.call::<&str, &str>("fetch", "https://evil.rust-lang.org.attacker.test/") {
        Ok(v) => println!("[http glob] UNEXPECTED {v}"),
        Err(e) => println!("[http glob] refused/failed: {}", e.to_string().lines().next().unwrap_or("")),
    }

    // --- 7. timeout on an infinite loop
    let t = Instant::now();
    match p.call::<&str, &str>("spin_forever", "") {
        Ok(v) => println!("[timeout] UNEXPECTED OK {v}"),
        Err(e) => println!("[timeout] after {:?}: {e}", t.elapsed()),
    }
    // is the plugin usable after a timeout?
    match p.call::<&str, &str>("echo", "after-timeout") {
        Ok(v) => println!("[after timeout] plugin still alive: {v}"),
        Err(e) => println!("[after timeout] plugin dead: {e}"),
    }

    // --- 7b. a guest that sleeps via WASI clock: does the timeout reach it?
    let t = Instant::now();
    match p.call::<&str, &str>("sleep_in_guest", "3000") {
        Ok(v) => println!("[wasi sleep] NOT interrupted after {:?}: {v}", t.elapsed()),
        Err(e) => println!("[wasi sleep] interrupted after {:?}: {e}", t.elapsed()),
    }

    // --- 7c. a guest blocked inside the HOST http call: does the timeout reach it?
    let t = Instant::now();
    match p.call::<&str, &str>("slow_http", "https://example.com/") {
        Ok(v) => println!("[http in-host] {v} after {:?}", t.elapsed()),
        Err(e) => println!("[http in-host] ERR after {:?}: {e}", t.elapsed()),
    }

    // --- 7c2. fair end-to-end: guest serialises JSON, HOST parses it back
    //          (extism has no Canonical ABI; the host must decode too)
    let mut total = std::time::Duration::ZERO;
    for _ in 0..1000 {
        let t = Instant::now();
        let out = p.call::<&str, &str>("render", "")?;
        let v: serde_json::Value = serde_json::from_str(out).unwrap();
        total += t.elapsed();
        std::hint::black_box(v);
    }
    println!("[render e2e incl. host json parse] mean={:?}", total / 1000);

    // --- 7c3. a BLOCKING host function: can the guest wait? at what cost?
    //          this mirrors molf measurement "blocking export, 100ms process = 102ms"
    let t = Instant::now();
    let out = p.call::<&str, &str>("call_host", "SLEEP100")?;
    println!("[blocking host fn] guest held for {:?} -> {out}", t.elapsed());

    // --- 7d. does guest state survive between calls?
    for _ in 0..3 { println!("[state] {}", p.call::<&str, &str>("bump", "")?); }
    println!("[state] after timeout above, counter kept counting? see numbers");

    // --- 7e. TWO VIEWS of one plugin, one of them blocked in a host import.
    //         This is molf's D39 scenario: one runtime, several addressable views.
    {
        let shared = std::sync::Arc::new(std::sync::Mutex::new(p));
        let a = shared.clone();
        let t0 = Instant::now();
        let h = std::thread::spawn(move || {
            let mut g = a.lock().unwrap();
            g.call::<&str, &str>("call_host", "SLEEP100").map(|s| s.to_string())
        });
        std::thread::sleep(std::time::Duration::from_millis(10));
        let t = Instant::now();
        let second = {
            let mut g = shared.lock().unwrap();
            let waited = t.elapsed();
            let r = g.call::<&str, &str>("echo", "view-2")?.to_string();
            (waited, r)
        };
        let _ = h.join().unwrap();
        println!("[two views] view 2 waited {:?} for the lock, then got {:?} (total {:?})",
                 second.0, second.1, t0.elapsed());
        p = std::sync::Arc::try_unwrap(shared).map_err(|_| anyhow::anyhow!("still shared"))?.into_inner().unwrap();
    }

    // memory limit: manifest says 1024 pages = 64 MiB
    match p.call::<&str, &str>("eat_memory", "256") {
        Ok(v) => println!("[memlimit] NOT enforced: {v}"),
        Err(e) => println!("[memlimit] enforced: {}", e.to_string().lines().next().unwrap_or("")),
    }
    match p.call::<&str, &str>("echo", "after-oom") {
        Ok(v) => println!("[after oom] plugin alive: {v}"),
        Err(e) => println!("[after oom] plugin dead: {}", e.to_string().lines().next().unwrap_or("")),
    }

    // --- 8. can two threads call one plugin instance?
    let cancel = p.cancel_handle();
    let p2 = std::sync::Arc::new(std::sync::Mutex::new(p));
    let a = p2.clone();
    let h = std::thread::spawn(move || {
        let mut g = a.lock().unwrap();
        g.call::<&str, &str>("spin_forever", "").map(|s| s.to_string())
    });
    std::thread::sleep(std::time::Duration::from_millis(200));
    let t = Instant::now();
    let ok = cancel.cancel();
    println!("[cancel] cancel() -> {ok:?}");
    let r = h.join().unwrap();
    println!("[cancel] guest returned after {:?}: {:?}", t.elapsed(), r.err().map(|e| e.to_string()));

    Ok(())
}
