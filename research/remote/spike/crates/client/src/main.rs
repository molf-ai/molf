//! The harness: one executable that is the daemon with `--daemon` and a
//! command-line client otherwise. It exists so the questions in `README.md`
//! get numbers instead of opinions; the product is `molf-window`.

use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use molf_client::{Client, Launch, RemoteSession};
use molf_proto::{Call, CallResult, Encoding, SessionId, Update};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("status");
    match command {
        "--daemon" => molf_daemon::run(),
        "status" => status(encoding_from(&args)),
        "spawn" => spawn(encoding_from(&args)),
        "list" => list(encoding_from(&args)),
        "run" => run_in_session(&args, encoding_from(&args)),
        "bench" => bench(&args),
        "kill" => kill(&args),
        "schema" => schema(),
        "scroll" => scroll(&args, encoding_from(&args)),
        "stop" => stop(encoding_from(&args)),
        other => {
            eprintln!(
                "usage: molf [--daemon|status|spawn|list|run <id> <cmd>|bench <cmd>|kill <id>|scroll <id> <row>|schema|stop] [--json]\n\
                 unknown command: {other}"
            );
            std::process::exit(2);
        }
    }
}

/// Prints the protocol's schema, from the same types the daemon speaks.
///
/// herdr does this (`herdr api schema --json`), and the reason is good: a
/// schema kept in a file drifts away from the build, one the build prints
/// cannot. This is what a client written in something other than Rust is
/// written against.
fn schema() -> anyhow::Result<()> {
    let mut generator = schemars::SchemaGenerator::default();
    let client = generator.root_schema_for::<molf_proto::ClientMessage>().to_value();
    let server = generator.root_schema_for::<molf_proto::ServerMessage>().to_value();
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "protocol": molf_proto::PROTOCOL,
            "subprotocols": [
                molf_proto::subprotocol(Encoding::Json),
                molf_proto::subprotocol(Encoding::MessagePack),
            ],
            "capabilities": molf_proto::CAPABILITIES,
            "client_to_daemon": client,
            "daemon_to_client": server,
        }))?
    );
    Ok(())
}

fn encoding_from(args: &[String]) -> Encoding {
    if args.iter().any(|a| a == "--json") { Encoding::Json } else { Encoding::MessagePack }
}

fn status(encoding: Encoding) -> anyhow::Result<()> {
    let cold = !molf_daemon::lifecycle::socket_answers();
    let began = Instant::now();
    let (client, _updates) = Client::open(encoding)?;
    println!(
        "daemon {} · protocol {} · up {}s · {} ({} to connect{})",
        client.hello.daemon,
        client.hello.protocol,
        client.hello.uptime_secs,
        encoding.name(),
        format_ms(began.elapsed()),
        if cold { ", started it" } else { "" }
    );
    println!("capabilities: {}", client.hello.capabilities.join(", "));
    Ok(())
}

/// Stops the daemon. Scripts need it: killing the sessions is not enough,
/// because the daemon lingers, and a lingering daemon from a previous build
/// answers the new one's calls by politely ignoring them.
fn stop(encoding: Encoding) -> anyhow::Result<()> {
    let (client, _updates) = Client::open(encoding)?;
    if !client.can("daemon.shutdown") {
        println!("this daemon is too old to stop itself; kill it");
        return Ok(());
    }
    client.call(Call::Shutdown);
    println!("daemon stopped");
    Ok(())
}

fn sessions(client: &Client) -> Vec<molf_proto::SessionInfo> {
    match client.call(Call::ListSessions) {
        CallResult::Sessions { sessions } => sessions,
        _ => Vec::new(),
    }
}

fn list(encoding: Encoding) -> anyhow::Result<()> {
    let (client, _updates) = Client::open(encoding)?;
    let sessions = sessions(&client);
    if sessions.is_empty() {
        println!("no sessions");
    }
    for session in sessions {
        println!(
            "{:>3}  {:<12} {:<24} {}x{} {} {:<8} {} rows of history",
            session.id.0,
            if session.name.is_empty() { "-" } else { &session.name },
            session.title.chars().take(24).collect::<String>(),
            session.cols,
            session.rows,
            if session.alive { "alive" } else { "dead " },
            session.foreground.as_deref().unwrap_or("-"),
            session.scrollback.total,
        );
    }
    Ok(())
}

fn spawn(encoding: Encoding) -> anyhow::Result<()> {
    let (client, _updates) = Client::open(encoding)?;
    let session = RemoteSession::spawn(client, Launch::shell(std::env::current_dir()?), None)?;
    println!("session {} started", session.id.0);
    Ok(())
}

fn kill(args: &[String]) -> anyhow::Result<()> {
    let target = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let (client, _updates) = Client::open(encoding_from(args))?;
    client.call(Call::Kill { session: SessionId(target) });
    println!("killed {target}");
    Ok(())
}

/// Types a command into an existing session and prints the screen afterwards,
/// from the copy. Nothing here parses a byte of terminal output: that is the
/// point.
fn run_in_session(args: &[String], encoding: Encoding) -> anyhow::Result<()> {
    let target = SessionId(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1));
    let command = args.get(2).cloned().unwrap_or_else(|| "echo hello".into());
    let (client, updates) = Client::open(encoding)?;
    let Some(info) = sessions(&client).into_iter().find(|s| s.id == target) else {
        anyhow::bail!("no session {}", target.0);
    };
    let session = RemoteSession::adopt(client, info);
    session.attach(80, 24, None);
    session.write(format!("{command}\n").as_bytes());
    drain(&updates, &session, Duration::from_millis(1500));
    for row in &session.frame().rows {
        let line: String = row.iter().map(|span| span.0.as_str()).collect();
        let line = line.trim_end();
        if !line.is_empty() {
            println!("{line}");
        }
    }
    Ok(())
}

/// Scrolls a session and prints what the viewport shows. The bisect between
/// "the daemon cannot scroll" and "the window cannot ask it to".
fn scroll(args: &[String], encoding: Encoding) -> anyhow::Result<()> {
    let target = SessionId(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1));
    let row: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    let (client, updates) = Client::open(encoding)?;
    let Some(info) = sessions(&client).into_iter().find(|s| s.id == target) else {
        anyhow::bail!("no session {}", target.0);
    };
    let session = RemoteSession::adopt(client, info);
    session.attach(120, 40, None);
    println!("before: {:?}", session.scrollbar());
    session.scroll(molf_proto::ScrollTo::Row { row });
    drain(&updates, &session, Duration::from_millis(600));
    println!("after:  {:?}", session.scrollbar());
    for line in session.frame().rows.iter().take(4) {
        let text: String = line.iter().map(|s| s.0.as_str()).collect();
        println!("    {}", text.trim_end());
    }
    Ok(())
}

/// The measurement that decides the shape of the protocol: how many bytes a
/// screen-update protocol carries for a program that prints a great deal, next
/// to how many a raw byte stream would have had to.
fn bench(args: &[String]) -> anyhow::Result<()> {
    let command = args.get(1).cloned().unwrap_or_else(|| "seq 1 200000".into());
    let interval: Option<u32> =
        args.iter().find_map(|a| a.strip_prefix("--interval=")).and_then(|v| v.parse().ok());
    let settle = Duration::from_millis(
        args.iter()
            .find_map(|a| a.strip_prefix("--settle="))
            .and_then(|v| v.parse().ok())
            .unwrap_or(3000),
    );

    println!(
        "{:<10} {:>12} {:>12} {:>10} {:>9} {:>8}   (interval {})",
        "encoding",
        "pty bytes",
        "wire bytes",
        "ratio",
        "updates",
        "time",
        interval.map(|i| format!("{i}ms")).unwrap_or_else(|| "as fast as it likes".into())
    );
    for encoding in [Encoding::Json, Encoding::MessagePack] {
        let (client, updates) = Client::open(encoding)?;
        let mut launch = Launch::shell(std::env::current_dir()?);
        launch.cols = 120;
        launch.rows = 40;
        let session =
            RemoteSession::spawn(client.clone(), launch, Some(format!("bench-{}", encoding.name())))?;
        session.attach(120, 40, interval);

        // The shell has to finish starting before it can be typed at, or the
        // measurement counts a prompt being drawn as if it were output. The
        // first run of this bench did exactly that and reported a command that
        // had never run.
        drain(&updates, &session, Duration::from_millis(1200));

        let baseline = client.traffic.received.load(Ordering::Relaxed);
        let began = Instant::now();
        session.write(format!("{command}\n").as_bytes());
        let seen = drain(&updates, &session, settle);
        let elapsed = began.elapsed();
        // Read the counter before asking anything else: a reply lands in the
        // same counter, and an early version of this measured itself.
        let wire = client.traffic.received.load(Ordering::Relaxed) - baseline;
        let pty =
            sessions(&client).into_iter().find(|s| s.id == session.id).map(|s| s.bytes).unwrap_or(0);

        println!(
            "{:<10} {:>12} {:>12} {:>9.1}x {:>9} {:>8}",
            encoding.name(),
            pty,
            wire,
            if wire == 0 { 0.0 } else { pty as f64 / wire as f64 },
            seen,
            format_ms(elapsed)
        );
        session.kill();
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// Folds updates into the session for a while, and says how many arrived.
fn drain(
    updates: &std::sync::mpsc::Receiver<Update>,
    session: &RemoteSession,
    budget: Duration,
) -> u64 {
    let deadline = Instant::now() + budget;
    let mut seen = 0;
    while Instant::now() < deadline {
        match updates.recv_timeout(Duration::from_millis(20)) {
            Ok(Update::Screen { delta }) if delta.session == session.id => {
                seen += 1;
                if !session.apply_screen(&delta) {
                    let (cols, rows) = session.size();
                    session.attach(cols, rows, None);
                }
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    seen
}

fn format_ms(duration: Duration) -> String {
    format!("{:.0}ms", duration.as_secs_f64() * 1000.0)
}
