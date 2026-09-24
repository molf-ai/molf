//! Load and measurement driver for a real `molf --daemon` process.
//!
//! The daemon runs as its own process on its own directories, so what
//! `/proc` says about it is the daemon's alone — the in-process harness of
//! the daemon's tests would mix the client's memory into every number.
//!
//! `perf-spike <scenario> [args]`, with `MOLF_BIN` pointing at the binary.

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_client::{Client, Event};
use molf_platform::Dirs;
use molf_proto::*;

const WAIT: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------- /proc

#[derive(Debug, Clone, Copy, Default)]
struct Sample {
    rss_kb: u64,
    anon_kb: u64,
    threads: u64,
    /// utime + stime, in clock ticks.
    cpu_ticks: u64,
    voluntary: u64,
    involuntary: u64,
}

fn field(status: &str, name: &str) -> u64 {
    status
        .lines()
        .find(|l| l.starts_with(name))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn sample(pid: u32) -> Sample {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let after = stat.rsplit_once(')').map(|(_, rest)| rest).unwrap_or("");
    let fields: Vec<&str> = after.split_whitespace().collect();
    // Fields 14 and 15 of stat, counted from the state (field 3) as index 0.
    let ticks = fields.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
        + fields.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let (mut voluntary, mut involuntary) = (0, 0);
    if let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) {
        for task in tasks.flatten() {
            let s = std::fs::read_to_string(task.path().join("status")).unwrap_or_default();
            voluntary += field(&s, "voluntary_ctxt_switches:");
            involuntary += field(&s, "nonvoluntary_ctxt_switches:");
        }
    }
    Sample {
        rss_kb: field(&status, "VmRSS:"),
        anon_kb: field(&status, "RssAnon:"),
        threads: field(&status, "Threads:"),
        cpu_ticks: ticks,
        voluntary,
        involuntary,
    }
}

/// Context switches per thread, by thread name.
fn per_thread(pid: u32) -> std::collections::BTreeMap<String, u64> {
    let mut out = std::collections::BTreeMap::new();
    if let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) {
        for task in tasks.flatten() {
            let s = std::fs::read_to_string(task.path().join("status")).unwrap_or_default();
            let name = std::fs::read_to_string(task.path().join("comm")).unwrap_or_default().trim().to_string();
            let tid = task.file_name().to_string_lossy().to_string();
            *out.entry(format!("{name} [{tid}]")).or_default() +=
                field(&s, "voluntary_ctxt_switches:") + field(&s, "nonvoluntary_ctxt_switches:");
        }
    }
    out
}

fn ticks_per_second() -> f64 {
    unsafe { libc::sysconf(libc::_SC_CLK_TCK) as f64 }
}

fn print_sample(label: &str, s: Sample) {
    println!(
        "{label:<40} rss {:>8.1} MiB  anon {:>8.1} MiB  threads {:>4}",
        s.rss_kb as f64 / 1024.0,
        s.anon_kb as f64 / 1024.0,
        s.threads
    );
}

// ---------------------------------------------------------------- daemon

struct Daemon {
    child: Child,
    dirs: Dirs,
    root: PathBuf,
}

impl Daemon {
    fn start() -> Daemon {
        let root = PathBuf::from(format!("/tmp/molf-perf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dirs = Dirs::new(root.join("config"), root.join("state"), root.join("run"));
        let bin = std::env::var("MOLF_BIN").expect("MOLF_BIN");
        let child = Command::new(bin)
            .arg("--daemon")
            .arg("--config-dir")
            .arg(root.join("config"))
            .arg("--state-dir")
            .arg(root.join("state"))
            .arg("--runtime-dir")
            .arg(root.join("run"))
            .env("MOLF_LOG", "warn")
            // No tray on the owner's desktop: the tray needs a display.
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stderr(std::fs::File::create(root.join("daemon.log")).unwrap())
            .spawn()
            .expect("daemon");
        let deadline = Instant::now() + WAIT;
        while !dirs.socket().exists() {
            assert!(Instant::now() < deadline, "no socket");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(200));
        Daemon { child, dirs, root }
    }

    /// The daemon forks away from the process we started (DM1): find it by
    /// its runtime directory.
    fn pid(&self) -> u32 {
        let out = Command::new("pgrep")
            .arg("-f")
            .arg("--")
            .arg(format!("--daemon .*{}", self.root.display()))
            .output()
            .expect("pgrep");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .find(|&pid: &u32| pid != self.child.id())
            .expect("daemon pid")
    }

    fn connect(&self) -> Peer {
        let (framed, hello) =
            molf_client::connect(&self.dirs.socket(), Encoding::MessagePack, "perf", CAPABILITIES).expect("connect");
        let (tx, rx) = channel();
        let client = Client::start(
            framed,
            hello,
            Box::new(move |event| {
                let _ = tx.send(event);
            }),
        )
        .expect("client");
        Peer { client, events: rx }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // The tray the daemon started goes with its runtime directory.
        let _ = Command::new("pkill").arg("-f").arg(self.root.to_string_lossy().to_string()).status();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Peer {
    client: Arc<Client>,
    events: Receiver<Event>,
}

impl Peer {
    fn call(&self, call: Call) -> CallResult {
        self.client.call_blocking(call, WAIT)
    }

    fn spawn(&self, program: &str, args: &[&str], cols: u16, rows: u16) -> SessionInfo {
        let request = Spawn {
            cwd: WirePath::new(Path::new("/tmp")),
            program: Some(program.into()),
            args: args.iter().map(|a| a.to_string()).collect(),
            cols,
            rows,
            name: None,
            colors: None,
            palette: None,
        };
        match self.call(Call::Spawn(request)) {
            CallResult::Spawned { session } => session,
            other => panic!("spawn: {other:?}"),
        }
    }

    fn attach(&self, session: SessionId, cols: u16, rows: u16) -> ScreenReplica {
        let mut replica = ScreenReplica::default();
        match self.call(Call::Attach { session, cols, rows, interval_ms: None, observer: false }) {
            CallResult::Screen { screen } => {
                replica.apply(&screen).expect("full");
            }
            other => panic!("attach: {other:?}"),
        }
        replica
    }

    fn enter(&self, s: &SessionInfo) {
        self.client.input(
            s.id,
            s.incarnation,
            InputEvent::Key(KeyInput { key: "enter".into(), mods: 0, text: None, action: KeyAction::Press }),
        );
    }

    fn drain(&self) {
        while self.events.try_recv().is_ok() {}
    }
}

fn text_of(replica: &ScreenReplica) -> String {
    replica.screen.rows.iter().map(|row| row.iter().map(|s| s.text.as_str()).collect::<String>() + "\n").collect()
}

fn wait_file(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(600);
    while !path.exists() {
        assert!(Instant::now() < deadline, "timeout waiting for {}", path.display());
        std::thread::sleep(Duration::from_millis(2));
    }
}

// ---------------------------------------------------------------- content

/// Deterministic text that looks like a busy agent's output: words, some
/// of them coloured, lines of varying length, now and then a wide char.
fn flood_file(path: &Path, megabytes: usize) {
    if path.exists() {
        return;
    }
    let words = [
        "fn",
        "let",
        "mut",
        "self",
        "impl",
        "struct",
        "match",
        "Some",
        "None",
        "return",
        "error:",
        "warning:",
        "Compiling",
        "src/lib.rs:42:7",
        "cargo",
        "test",
        "ok",
        "passed",
        "use",
        "std::sync::Arc",
        "->",
        "=>",
        "{",
        "}",
        "日本語",
        "✓",
        "const",
        "pub",
        "where",
        "async",
        "await",
    ];
    let mut seed: u64 = 0x9e3779b97f4a7c15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut written = 0;
    while written < megabytes << 20 {
        let mut line = String::new();
        let n = 3 + next() % 18;
        for _ in 0..n {
            let w = words[(next() % words.len() as u64) as usize];
            match next() % 10 {
                0 => line.push_str(&format!("\x1b[1;3{}m{w}\x1b[0m ", 1 + next() % 6)),
                1 => line.push_str(&format!("\x1b[38;5;{}m{w}\x1b[39m ", next() % 256)),
                2 => line.push_str(&format!("\x1b[48;2;40;40;{}m{w}\x1b[49m ", next() % 256)),
                _ => {
                    line.push_str(w);
                    line.push(' ');
                }
            }
        }
        line.push('\n');
        written += line.len();
        out.write_all(line.as_bytes()).unwrap();
    }
}

// ---------------------------------------------------------------- scenarios

/// Memory and threads: bare, then with N idle shells, then with each shell's
/// scrollback full, then attached.
fn memory(n: usize, lines: usize, realistic: bool) {
    let flood = PathBuf::from("/tmp/molf-perf-flood-64.txt");
    if realistic {
        flood_file(&flood, 64);
    }
    let daemon = Daemon::start();
    let pid = daemon.pid();
    let peer = daemon.connect();
    let base = sample(pid);
    print_sample("bare daemon", base);

    let root = daemon.root.clone();
    let mut sessions = Vec::new();
    for i in 0..n {
        let done = root.join(format!("done-{i}"));
        // Waits for Enter, then prints `lines` lines of 118 columns, then idles.
        // Realistic: coloured build output, a different slice per session.
        let print = if realistic {
            format!("tail -n +{} {} | head -n {lines}", 1 + i * lines, flood.display())
        } else {
            format!(
                "awk 'BEGIN{{for(i=0;i<{lines};i++){{printf \"%08d \", i; for(j=0;j<11;j++) printf \"abcdefghi \"; print \"\"}}}}'"
            )
        };
        let script = format!("read x; {print}; touch {}; exec sleep 100000", done.display());
        sessions.push((peer.spawn("/bin/sh", &["-c", &script], 120, 40), done));
    }
    std::thread::sleep(Duration::from_millis(500));
    let idle = sample(pid);
    print_sample(&format!("{n} idle sessions"), idle);
    println!(
        "  per session: rss {:.1} KiB, threads {:.2}",
        (idle.rss_kb - base.rss_kb) as f64 / n as f64,
        (idle.threads - base.threads) as f64 / n as f64
    );

    for (s, _) in &sessions {
        peer.enter(s);
    }
    for (_, done) in &sessions {
        wait_file(done);
    }
    // Long enough for the daemon to compress what went quiet (DM11).
    std::thread::sleep(Duration::from_millis(2000));
    let full = sample(pid);
    print_sample(&format!("{n} sessions, {lines} lines each"), full);
    println!(
        "  per session: rss {:.1} MiB  ({:.0} B per line of 118 cols)",
        (full.rss_kb - idle.rss_kb) as f64 / 1024.0 / n as f64,
        (full.rss_kb - idle.rss_kb) as f64 * 1024.0 / (n * lines) as f64
    );

    let mut replicas = Vec::new();
    for (s, _) in &sessions {
        replicas.push(peer.attach(s.id, 120, 40));
    }
    std::thread::sleep(Duration::from_millis(500));
    let attached = sample(pid);
    print_sample("all attached 120x40", attached);

    // Idle for a while with everything attached: nothing should run.
    peer.drain();
    let t0 = Instant::now();
    let a = sample(pid);
    let ta = per_thread(pid);
    std::thread::sleep(Duration::from_secs(10));
    let b = sample(pid);
    let tb = per_thread(pid);
    for (name, after) in &tb {
        let d = after - ta.get(name).copied().unwrap_or(0);
        if d > 0 {
            println!("  thread {name}: {:.1} wakeups/s", d as f64 / 10.0);
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    let mut updates = 0;
    while peer.events.try_recv().is_ok() {
        updates += 1;
    }
    println!(
        "idle 10 s attached: cpu {:.2}%  wakeups {:.1}/s (voluntary {} involuntary {})  updates {updates}",
        (b.cpu_ticks - a.cpu_ticks) as f64 / ticks_per_second() / secs * 100.0,
        (b.voluntary + b.involuntary - a.voluntary - a.involuntary) as f64 / secs,
        b.voluntary - a.voluntary,
        b.involuntary - a.involuntary
    );
    // Scrolling through the history of one session: search allocates?
    for (s, _) in &sessions {
        peer.call(Call::Kill { session: s.id, incarnation: s.incarnation });
    }
    std::thread::sleep(Duration::from_millis(1000));
    print_sample("after killing all", sample(pid));
}

/// Throughput: `cat` of a big coloured file, with a watcher or without.
fn flood(megabytes: usize, watchers: usize, cols: u16, rows: u16) {
    let file = PathBuf::from(format!("/tmp/molf-perf-flood-{megabytes}.txt"));
    flood_file(&file, megabytes);
    let daemon = Daemon::start();
    let pid = daemon.pid();
    let peers: Vec<Peer> = (0..watchers.max(1)).map(|_| daemon.connect()).collect();
    let done = daemon.root.join("done");
    let script = format!("read x; cat {}; touch {}; exec sleep 100000", file.display(), done.display());
    let s = peers[0].spawn("/bin/sh", &["-c", &script], cols, rows);
    let mut replicas: Vec<ScreenReplica> = Vec::new();
    for peer in peers.iter().take(watchers) {
        replicas.push(peer.attach(s.id, cols, rows));
    }
    std::thread::sleep(Duration::from_millis(300));
    for peer in &peers {
        peer.drain();
    }
    let a = sample(pid);
    let t0 = Instant::now();
    peers[0].enter(&s);

    // The first watcher is read on this thread; the others drain in theirs.
    let mut frames = 0u64;
    let mut bytes = 0u64;
    let mut apply = Duration::ZERO;
    let mut rows_sent = 0u64;
    let mut max_gap = Duration::ZERO;
    let mut last = Instant::now();
    let mut peak = a;
    let mut finished_at = None;
    loop {
        if finished_at.is_none() && done.exists() {
            finished_at = Some(t0.elapsed());
        }
        let now = sample(pid);
        if now.rss_kb > peak.rss_kb {
            peak = now;
        }
        if watchers == 0 {
            if finished_at.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        match peers[0].events.recv_timeout(Duration::from_millis(5)) {
            Ok(Event::Update(update)) => {
                if let Update::Screen { delta } = *update {
                    frames += 1;
                    let gap = last.elapsed();
                    if frames > 1 && finished_at.is_none() {
                        max_gap = max_gap.max(gap);
                    }
                    last = Instant::now();
                    bytes += Encoding::MessagePack.encode(&delta).unwrap().len() as u64;
                    rows_sent += delta.rows.len() as u64;
                    let t = Instant::now();
                    if replicas[0].apply(&delta).is_err() {
                        replicas[0] = peers[0].attach(s.id, cols, rows);
                    }
                    apply += t.elapsed();
                }
                for peer in peers.iter().skip(1) {
                    peer.drain();
                }
            }
            Ok(_) => {}
            Err(_) => {
                if finished_at.is_some() && last.elapsed() > Duration::from_millis(300) {
                    break;
                }
            }
        }
    }
    let total = finished_at.unwrap();
    let b = sample(pid);
    let cpu = (b.cpu_ticks - a.cpu_ticks) as f64 / ticks_per_second();
    println!(
        "flood {megabytes} MiB {cols}x{rows}, {watchers} watcher(s): {:.2} s = {:.1} MiB/s; daemon cpu {:.2} s ({:.0}% of wall)",
        total.as_secs_f64(),
        megabytes as f64 / total.as_secs_f64(),
        cpu,
        cpu / total.as_secs_f64() * 100.0
    );
    println!("  daemon rss before {:.1} MiB, peak {:.1} MiB", a.rss_kb as f64 / 1024.0, peak.rss_kb as f64 / 1024.0);
    if watchers > 0 {
        println!(
            "  frames {frames} ({:.1}/s), wire {:.1} KiB/frame, {:.1} rows/frame, max gap {:.1} ms, client apply {:.1} µs/frame",
            frames as f64 / total.as_secs_f64(),
            bytes as f64 / 1024.0 / frames as f64,
            rows_sent as f64 / frames as f64,
            max_gap.as_secs_f64() * 1000.0,
            apply.as_secs_f64() * 1e6 / frames as f64
        );
        let text = text_of(&replicas[0]);
        println!("  final screen present: {}", !text.trim().is_empty());
    }
}

/// Keystroke → echo on screen, through the daemon, with a real pty.
fn latency(count: usize, background: bool) {
    let daemon = Daemon::start();
    let peer = daemon.connect();
    // `cat` with the line discipline echoing: the echo is the kernel's, so
    // what is measured is the daemon's path and the client's.
    let s = peer.spawn("/bin/sh", &["-c", "stty -icanon; exec cat >/dev/null"], 120, 40);
    let mut replica = peer.attach(s.id, 120, 40);
    // Other sessions printing while we type: does their output delay ours?
    let noisy: Vec<SessionInfo> = if background {
        (0..4).map(|_| peer.spawn("/bin/sh", &["-c", "while :; do seq 1 200; sleep 0.01; done"], 120, 40)).collect()
    } else {
        Vec::new()
    };
    let mut noisy_replicas: Vec<ScreenReplica> = noisy.iter().map(|n| peer.attach(n.id, 120, 40)).collect();
    std::thread::sleep(Duration::from_millis(500));
    peer.drain();
    let mut samples = Vec::with_capacity(count);
    let letters = b"abcdefghijklmnopqrstuvwxyz";
    let mut jitter: u64 = 12345;
    for i in 0..count {
        if i % 100 == 99 {
            // Keep the line short: a new line every hundred keys.
            peer.enter(&s);
            std::thread::sleep(Duration::from_millis(30));
            peer.drain();
            replica = peer.attach(s.id, 120, 40);
            // The attach just drew a picture; a key inside its frame would
            // measure the pace, not the path.
            std::thread::sleep(Duration::from_millis(30));
        }
        let before = text_of(&replica);
        let letter = letters[i % letters.len()] as char;
        let t0 = Instant::now();
        peer.client.input(s.id, s.incarnation, InputEvent::Text { text: letter.to_string() });
        loop {
            match peer.events.recv_timeout(WAIT) {
                Ok(Event::Update(update)) => match *update {
                    Update::Screen { delta } if delta.session == s.id => {
                        if replica.apply(&delta).is_err() {
                            replica = peer.attach(s.id, 120, 40);
                        }
                        if text_of(&replica) != before {
                            samples.push(t0.elapsed());
                            break;
                        }
                    }
                    Update::Screen { delta } => {
                        if let Some(k) = noisy.iter().position(|n| n.id == delta.session) {
                            let _ = noisy_replicas[k].apply(&delta);
                        }
                    }
                    _ => {}
                },
                other => panic!("no echo: {:?}", other.is_ok()),
            }
        }
        // A random pause: a fixed one locks to the pump's 16 ms beat and
        // measures the phase, not the latency.
        jitter = jitter.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        std::thread::sleep(Duration::from_micros(20_000 + (jitter >> 33) % 60_000));
    }
    samples.sort();
    let q = |p: f64| samples[((samples.len() as f64 * p) as usize).min(samples.len() - 1)].as_secs_f64() * 1000.0;
    println!(
        "key→echo ({} keys{}): p50 {:.2} ms  p95 {:.2} ms  p99 {:.2} ms  max {:.2} ms",
        count,
        if background { ", 4 noisy sessions" } else { "" },
        q(0.5),
        q(0.95),
        q(0.99),
        q(1.0)
    );
}

/// The floor under any cross-thread path on this machine: one thread wakes
/// another after an idle pause, and the other answers.
fn hops(count: usize) {
    let (to, from_main) = channel::<Instant>();
    let (back, from_worker) = channel::<Duration>();
    std::thread::spawn(move || {
        while let Ok(sent) = from_main.recv() {
            back.send(sent.elapsed()).unwrap();
        }
    });
    let mut one_way = Vec::new();
    let mut round = Vec::new();
    for i in 0..count {
        let t = Instant::now();
        to.send(t).unwrap();
        one_way.push(from_worker.recv().unwrap());
        round.push(t.elapsed());
        std::thread::sleep(Duration::from_micros(20_000 + (i as u64 * 7919) % 40_000));
    }
    one_way.sort();
    round.sort();
    let q = |v: &Vec<Duration>, p: f64| v[(v.len() as f64 * p) as usize].as_secs_f64() * 1e6;
    println!(
        "thread wake after idle: one way p50 {:.0} µs p95 {:.0} µs; round trip p50 {:.0} µs p95 {:.0} µs",
        q(&one_way, 0.5),
        q(&one_way, 0.95),
        q(&round, 0.5),
        q(&round, 0.95)
    );
}

/// CPU, wake-ups and memory of any process over a window of time: the GUI.
fn watch(pid: u32, secs: f64, threads: bool) {
    let a = sample(pid);
    let ta = per_thread(pid);
    std::thread::sleep(Duration::from_secs_f64(secs));
    let b = sample(pid);
    let tb = per_thread(pid);
    print_sample(&format!("pid {pid}"), b);
    println!(
        "  over {secs:.0} s: cpu {:.1}%  wakeups {:.1}/s",
        (b.cpu_ticks - a.cpu_ticks) as f64 / ticks_per_second() / secs * 100.0,
        (b.voluntary + b.involuntary - a.voluntary - a.involuntary) as f64 / secs
    );
    if threads {
        for (name, after) in &tb {
            let d = after - ta.get(name).copied().unwrap_or(0);
            if d as f64 / secs >= 0.5 {
                println!("  thread {name}: {:.1} wakeups/s", d as f64 / secs);
            }
        }
    }
}

/// Types a line into every session of a daemon the window started.
fn type_into(runtime: &str, line: &str) {
    let dirs = Dirs::new("/nonexistent", "/nonexistent", runtime);
    let (framed, hello) =
        molf_client::connect(&dirs.socket(), Encoding::MessagePack, "perf", CAPABILITIES).expect("connect");
    let client = Client::start(framed, hello, Box::new(|_| {})).expect("client");
    let CallResult::Sessions { sessions, .. } = client.call_blocking(Call::ListSessions, WAIT) else { panic!() };
    for s in sessions {
        client.input(s.id, s.incarnation, InputEvent::Text { text: line.replace("\\n", "\r") });
    }
    std::thread::sleep(Duration::from_millis(200));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize, default: usize| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(default);
    match args.first().map(String::as_str) {
        Some("memory") => memory(arg(1, 10), arg(2, 10_000), false),
        Some("memory-real") => memory(arg(1, 10), arg(2, 10_000), true),
        Some("flood") => flood(arg(1, 64), arg(2, 1), arg(3, 120) as u16, arg(4, 40) as u16),
        Some("watch") => watch(arg(1, 0) as u32, arg(2, 10) as f64, true),
        Some("type") => type_into(&args[1], &args[2]),
        Some("hops") => hops(arg(1, 300)),
        Some("latency") => latency(arg(1, 300), false),
        Some("latency-noisy") => latency(arg(1, 300), true),
        _ => eprintln!("memory N LINES | flood MB WATCHERS COLS ROWS | latency N | latency-noisy N"),
    }
}
