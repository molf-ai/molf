//! The command line role (DM22): `status`, `list`, `spawn`, `stop`, `schema`.
//!
//! It speaks the same protocol as the window and never takes the GUI's seat.
//! Looking at a daemon (`status`, `list`) never starts one; `stop` on a
//! machine without a daemon is a success, because nothing is what was wanted.

use std::{path::PathBuf, sync::atomic::AtomicBool, time::Duration};

use molf_client::{Client, Event};
use molf_proto::{Call, CallResult, Encoding, Lifecycle, SessionInfo, Spawn, WirePath};
use molf_settings::paths::Dirs;

use crate::t;

/// The command line may block: it has nothing else to do. Long enough for a
/// loaded machine, short enough that a wedged daemon is reported, not awaited.
const ANSWER: Duration = Duration::from_secs(10);

pub const COMMANDS: &[&str] = &["status", "list", "spawn", "stop", "schema"];

/// What the CLI tells the daemon it can do: nothing about screens, so it is
/// never sent what it would not draw.
const CAPABILITIES: &[&str] = &["session.spawn", "map.sessions", "daemon.shutdown"];

pub fn run(command: &str, args: &[String], dirs: &Dirs) -> i32 {
    let encoding = if args.iter().any(|a| a == "--json") { Encoding::Json } else { Encoding::MessagePack };
    match command {
        "schema" => schema(),
        "status" => status(dirs, encoding),
        "list" => list(dirs, encoding),
        "stop" => stop(dirs, encoding),
        "spawn" => spawn(dirs, encoding, args),
        _ => unreachable!("main dispatches only COMMANDS"),
    }
}

fn client_name() -> String {
    format!("molf-cli/{}", env!("CARGO_PKG_VERSION"))
}

/// A connection to a daemon that is already there, or `None`.
fn existing(dirs: &Dirs, encoding: Encoding) -> Option<std::sync::Arc<Client>> {
    let (framed, hello) = molf_client::connect(&dirs.socket(), encoding, &client_name(), CAPABILITIES).ok()?;
    Client::start(framed, hello, Box::new(|_: Event| {})).ok()
}

/// Prints the protocol's schema from the same types the daemon speaks: a
/// schema kept in a file drifts away from the build, one the build prints
/// cannot. No connection is made.
fn schema() -> i32 {
    let mut generator = schemars::SchemaGenerator::default();
    let client = generator.root_schema_for::<molf_proto::ClientMessage>().to_value();
    let server = generator.root_schema_for::<molf_proto::ServerMessage>().to_value();
    let document = serde_json::json!({
        "protocol": molf_proto::PROTOCOL,
        "subprotocols": [molf_proto::subprotocol(Encoding::Json), molf_proto::subprotocol(Encoding::MessagePack)],
        "capabilities": molf_proto::CAPABILITIES,
        "client_to_daemon": client,
        "daemon_to_client": server,
    });
    println!("{}", serde_json::to_string_pretty(&document).expect("a schema is plain JSON"));
    0
}

fn status(dirs: &Dirs, encoding: Encoding) -> i32 {
    let Some(client) = existing(dirs, encoding) else {
        println!("{}", t!("cli-status-absent", socket = dirs.socket().display().to_string()));
        return 1;
    };
    let sessions = match client.call_blocking(Call::ListSessions, ANSWER) {
        CallResult::Sessions { sessions, .. } => sessions,
        _ => Vec::new(),
    };
    let running = sessions.iter().filter(|s| s.lifecycle.is_running()).count();
    println!(
        "{}",
        t!(
            "cli-status-running",
            version = client.hello.daemon_version.clone(),
            protocol = client.hello.protocol,
            run = client.hello.run.clone(),
            uptime = client.hello.uptime_secs
        )
    );
    println!("{}", t!("cli-status-sessions", total = sessions.len(), running = running));
    0
}

fn lifecycle_label(session: &SessionInfo) -> String {
    match &session.lifecycle {
        Lifecycle::Running => t!("cli-lifecycle-running"),
        Lifecycle::Exited { code } => t!("cli-lifecycle-exited", code = i64::from(*code)),
        Lifecycle::Interrupted => t!("cli-lifecycle-interrupted"),
        Lifecycle::Stopped => t!("cli-lifecycle-stopped"),
        Lifecycle::MissingCwd => t!("cli-lifecycle-missing-cwd"),
        Lifecycle::Failed { .. } => t!("cli-lifecycle-failed"),
        Lifecycle::Unknown => t!("cli-lifecycle-unknown"),
    }
}

fn list(dirs: &Dirs, encoding: Encoding) -> i32 {
    let Some(client) = existing(dirs, encoding) else {
        println!("{}", t!("cli-status-absent", socket = dirs.socket().display().to_string()));
        return 1;
    };
    let CallResult::Sessions { sessions, .. } = client.call_blocking(Call::ListSessions, ANSWER) else {
        eprintln!("{}", t!("cli-no-answer"));
        return 1;
    };
    if sessions.is_empty() {
        println!("{}", t!("cli-list-empty"));
    }
    for session in sessions {
        // Columns are laid out here, outside the catalogue (L4, rule 5).
        println!(
            "{:>3}  {:<24} {:<14} {:<10} {}",
            session.ordinal,
            session.name,
            lifecycle_label(&session),
            session.agent.as_ref().map(|a| a.name.clone()).or(session.foreground.clone()).unwrap_or_default(),
            session.cwd.display(),
        );
    }
    0
}

fn stop(dirs: &Dirs, encoding: Encoding) -> i32 {
    let Some(client) = existing(dirs, encoding) else {
        println!("{}", t!("cli-stop-absent"));
        return 0;
    };
    match client.call_blocking(Call::Shutdown, ANSWER) {
        CallResult::Ok => {
            println!("{}", t!("cli-stop-done"));
            0
        }
        // A lost answer says nothing about whether the daemon stopped, and it
        // is not asked twice (PR16).
        _ => {
            eprintln!("{}", t!("cli-no-answer"));
            1
        }
    }
}

fn spawn(dirs: &Dirs, encoding: Encoding, args: &[String]) -> i32 {
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let cwd = value("--cwd").map(PathBuf::from).or_else(|| std::env::current_dir().ok());
    let Some(cwd) = cwd.and_then(|dir| std::fs::canonicalize(dir).ok()) else {
        eprintln!("{}", t!("cli-spawn-no-folder"));
        return 1;
    };
    let home = value("--project").map(|root| WirePath::new(PathBuf::from(root)));
    let mut command = args.iter().skip_while(|a| *a != "--").skip(1).cloned();
    let program = command.next();

    let cancel = AtomicBool::new(false);
    let connection = molf_client::connect_or_start(dirs, encoding, &client_name(), CAPABILITIES, &cancel)
        .and_then(|(framed, hello, _)| Client::start(framed, hello, Box::new(|_: Event| {})));
    let client = match connection {
        Ok(client) => client,
        Err(error) => {
            eprintln!("{}", t!("cli-no-daemon", reason = error.to_string()));
            return 1;
        }
    };
    let request = Spawn {
        cwd: WirePath::new(cwd),
        program,
        args: command.collect(),
        cols: 80,
        rows: 24,
        home,
        name: None,
        colors: None,
        palette: None,
    };
    match client.call_blocking(Call::Spawn(request), ANSWER) {
        CallResult::Spawned { session } => {
            println!("{}", t!("cli-spawned", ordinal = session.ordinal, name = session.name));
            0
        }
        CallResult::Error(error) => {
            // The code picks the sentence; the daemon's message is a
            // diagnostic and goes to stderr as such (L5).
            eprintln!("{}", crate::errors::describe(&error));
            if let Some(message) = &error.message {
                eprintln!("{message}");
            }
            1
        }
        _ => {
            eprintln!("{}", t!("cli-no-answer"));
            1
        }
    }
}
