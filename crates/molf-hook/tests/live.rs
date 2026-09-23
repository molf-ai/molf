//! The adapters against the **real** CLIs on this machine. DM15 asks for this
//! before support is claimed, and AGENTS.md asks for a way to re-check a
//! premise when its ground moves — a new CLI release is exactly that.
//!
//! Ignored by default: each test sends one tiny prompt and so spends the
//! account's quota. They need a CLI that is installed and logged in.
//!
//! ```text
//! cargo test -p molf-hook --test live -- --ignored --nocapture claude_live
//! cargo test -p molf-hook --test live -- --ignored --nocapture codex_live
//! ```
//!
//! - `MOLF_LIVE_PROMPT` — the prompt (default: a one-word reply, no tools).
//! - `MOLF_LIVE_DRY` — for Codex: stop after asking it how it sees molf's hooks
//!   (recognised events, timeouts, trust). That part costs nothing.
//! - `MOLF_LIVE_KEEP` — a directory to keep what the hooks sent in
//!   (`<agent>-raw.jsonl`, one `{"event", "payload"}` per line, the shape of
//!   `fixtures/`) and, for Claude Code, its hook debug log. The payloads
//!   contain the prompt and local paths; they are for making fixtures by hand,
//!   not for committing as they are.
//!
//! Each run also plants a hook *of the user's own* in the temporary project —
//! `.claude/settings.json`, `.codex/hooks.json` — that appends the event's name
//! to `user-hook.log`, and checks that it ran next to molf's: "the user's hooks
//! are preserved" (DM15) is a premise like any other.
//!
//! Nothing of the user's is written: the CLIs run in a temporary directory with
//! molf's hooks attached by the shim, exactly as in a molf terminal. For Codex
//! the test plays a user who has already accepted the hooks in Codex's review
//! dialog, by passing that acceptance as one more flag of *the user's*; the
//! product itself never does this (see `molf-agents/src/codex.rs`).

use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use molf_agents::{HookEvent, Signal};

const HOOK: &str = env!("CARGO_BIN_EXE_molf-hook");

struct Live {
    root: tempfile::TempDir,
    path: std::ffi::OsString,
    recorder: PathBuf,
    events: Arc<Mutex<Vec<HookEvent>>>,
    raw: Arc<Mutex<Vec<String>>>,
    _handle: molf_agents::ListenerHandle,
}

fn live() -> Live {
    let root = tempfile::tempdir().unwrap();
    // A space and a quote in every path molf generates or is given.
    let base = root.path().join("it's live");
    // The runtime directory plain, as Codex's adapter needs it.
    let (shims, runtime, work) = (base.join("shim dir"), root.path().join("runtime"), base.join("work dir"));
    std::fs::create_dir_all(&work).unwrap();

    // Waited for: a CLI too old for its adapter loses its shim only once its
    // version is known.
    let (sender, reports) = mpsc::channel();
    molf_agents::install(&shims, &runtime, Path::new(HOOK), move |reports| sender.send(reports).unwrap()).unwrap();
    for report in reports.recv().unwrap() {
        println!("{report}");
    }

    let events = Arc::new(Mutex::new(Vec::new()));
    let socket = base.join("hooks.sock");
    let handle = molf_agents::listen(&socket, {
        let events = events.clone();
        move |event| events.lock().unwrap().push(event)
    })
    .unwrap();

    // Between the hook and the listener sits a recorder, so the CLI's real
    // payloads can be kept. One connection at a time, read to the end and
    // passed on, which keeps the order.
    let recorder = base.join("rec.sock");
    let raw = Arc::new(Mutex::new(Vec::new()));
    let listener = UnixListener::bind(&recorder).unwrap();
    std::thread::spawn({
        let raw = raw.clone();
        move || {
            for mut client in listener.incoming().flatten() {
                let mut message = Vec::new();
                let _ = client.read_to_end(&mut message);
                raw.lock().unwrap().push(fixture_line(&message));
                if let Ok(mut forward) = UnixStream::connect(&socket) {
                    let _ = forward.write_all(&message);
                }
            }
        }
    });

    let mut dirs = vec![shims];
    dirs.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    Live {
        path: std::env::join_paths(dirs).unwrap(),
        root,
        recorder,
        events,
        raw,
        _handle: handle,
    }
}

impl Live {
    fn work(&self) -> PathBuf {
        self.root.path().join("it's live/work dir")
    }

    /// The CLI by name, off `PATH`, with the session's markers — a molf pty.
    fn command(&self, name: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(format!("exec {name} \"$@\"")).arg("sh");
        command.current_dir(self.work()).env("PATH", &self.path);
        command
            .env("MOLF_SOCKET", &self.recorder)
            .env("MOLF_SESSION", "7")
            .env("MOLF_INCARNATION", "2");
        command.env_remove("MOLF_AGENT_RUN");
        command
    }

    fn finish(self, agent: &str) -> Vec<Signal> {
        // The last hook has exited, but its line may still be on its way
        // through the recorder.
        std::thread::sleep(Duration::from_millis(500));
        let events = self.events.lock().unwrap().clone();
        println!("--- {} signals", events.len());
        for event in &events {
            let shown = match &event.signal {
                Signal::Prompt { text } => format!("Prompt {{ {} chars }}", text.chars().count()),
                other => format!("{other:?}"),
            };
            println!(
                "session {} incarnation {} agent {} run {} -> {shown}",
                event.session, event.incarnation, event.agent.name(), event.run
            );
        }
        if let Some(keep) = std::env::var_os("MOLF_LIVE_KEEP") {
            std::fs::create_dir_all(&keep).unwrap();
            std::fs::write(
                Path::new(&keep).join(format!("{agent}-raw.jsonl")),
                self.raw.lock().unwrap().concat(),
            )
            .unwrap();
        }
        assert!(
            events
                .iter()
                .all(|event| (event.session, event.incarnation, event.agent.name()) == (7, 2, agent))
        );
        let run = &events.first().expect("no hook fired at all").run;
        assert!(events.iter().all(|event| &event.run == run), "one launch, one run id");
        events.into_iter().map(|event| event.signal).collect()
    }
}

/// One hook's message in the shape of `fixtures/`: the event's name and its
/// payload, which is `null` where the hook sent none or not JSON.
fn fixture_line(message: &[u8]) -> String {
    let end = message.iter().position(|&byte| byte == b'\n').unwrap_or(message.len());
    let header: serde_json::Value = serde_json::from_slice(&message[..end]).unwrap_or_default();
    let payload: serde_json::Value = serde_json::from_slice(message.get(end + 1..).unwrap_or_default()).unwrap_or_default();
    format!("{}\n", serde_json::json!({ "event": header["event"], "payload": payload }))
}

const USER_HOOK_EVENTS: [&str; 4] = ["UserPromptSubmit", "PreToolUse", "PostToolUse", "Stop"];

/// The same shape for both CLIs: Codex took Claude Code's hooks file format.
fn user_hooks() -> String {
    let hooks: serde_json::Map<String, serde_json::Value> = USER_HOOK_EVENTS
        .iter()
        .map(|event| {
            let command = format!("echo {event} >> user-hook.log");
            (
                event.to_string(),
                serde_json::json!([{ "hooks": [{ "type": "command", "command": command }] }]),
            )
        })
        .collect();
    serde_json::json!({ "hooks": hooks }).to_string()
}

fn user_hook_log(live: &Live) -> Vec<String> {
    let log = std::fs::read_to_string(live.work().join("user-hook.log")).unwrap_or_default();
    println!(
        "--- the user's own hooks ran for: {:?}",
        log.lines().collect::<Vec<_>>()
    );
    log.lines().map(str::to_string).collect()
}

fn prompt() -> String {
    std::env::var("MOLF_LIVE_PROMPT").unwrap_or_else(|_| "reply with the single word ok".into())
}

#[test]
#[ignore = "runs the real Claude Code and spends its quota; see the module comment"]
fn claude_live() {
    let live = live();
    std::fs::create_dir_all(live.work().join(".claude")).unwrap();
    std::fs::write(live.work().join(".claude/settings.json"), user_hooks()).unwrap();
    let mut command = live.command("claude");
    command.args(["-p", &prompt(), "--model", "haiku"]);
    if let Some(keep) = std::env::var_os("MOLF_LIVE_KEEP") {
        std::fs::create_dir_all(&keep).unwrap();
        command
            .arg("--debug-file")
            .arg(Path::new(&keep).join("claude-debug.log"));
    }
    let output = command.stdin(Stdio::null()).output().unwrap();
    println!(
        "--- claude exited {:?}\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout)
    );

    // What fired is reported before anything is asserted: a run that failed —
    // a quota, an outage — still cost a prompt and still shows what the CLI
    // does in that case.
    let theirs = user_hook_log(&live);
    let signals = live.finish("claude");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(
        theirs.contains(&"UserPromptSubmit".to_string()) && theirs.contains(&"Stop".to_string()),
        "the user's hooks must survive ours"
    );
    assert_eq!(signals.first(), Some(&Signal::Started));
    assert!(signals.iter().any(|signal| matches!(signal, Signal::Prompt { .. })));
    assert!(signals.contains(&Signal::Done));
    assert_eq!(signals.last(), Some(&Signal::Ended));
}

#[test]
#[ignore = "runs the real Codex and spends its quota; see the module comment"]
fn codex_live() {
    let live = live();
    std::fs::create_dir_all(live.work().join(".codex")).unwrap();
    std::fs::write(live.work().join(".codex/hooks.json"), user_hooks()).unwrap();
    let trust = codex_trust(&live);
    if std::env::var_os("MOLF_LIVE_DRY").is_some() {
        return;
    }
    let mut command = live.command("codex");
    command.args([
        "-c",
        &trust,
        "-c",
        &project_trust(&live),
        "exec",
        "--skip-git-repo-check",
        &prompt(),
    ]);
    let output = command.stdin(Stdio::null()).output().unwrap();
    println!(
        "--- codex exited {:?}\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout)
    );
    println!("--- codex stderr\n{}", String::from_utf8_lossy(&output.stderr));

    let theirs = user_hook_log(&live);
    let signals = live.finish("codex");
    assert!(output.status.success());
    assert!(
        theirs.contains(&"UserPromptSubmit".to_string()) && theirs.contains(&"Stop".to_string()),
        "the user's hooks must survive ours"
    );
    assert!(signals.iter().any(|signal| matches!(signal, Signal::Prompt { .. })));
    assert!(signals.contains(&Signal::Done));
}

/// A user who trusts the project directory, which is what makes Codex read its
/// `.codex/` at all.
fn project_trust(live: &Live) -> String {
    format!(
        "projects={{{}={{trust_level=\"trusted\"}}}}",
        serde_json::Value::from(live.work().to_string_lossy())
    )
}

/// Asks Codex — through the shim, so with molf's hooks attached — how it sees
/// those hooks, and turns the answer into the flag a user's acceptance would
/// amount to. No model is involved in this call.
fn codex_trust(live: &Live) -> String {
    let mut server = live
        .command("codex")
        .args(["-c", &project_trust(live), "app-server"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = server.stdin.take().unwrap();
    let cwd = live.work();
    for message in [
        serde_json::json!({ "id": 1, "method": "initialize", "params": { "clientInfo": { "name": "molf-live-test", "title": "molf live test", "version": "0" } } }),
        serde_json::json!({ "method": "initialized" }),
        serde_json::json!({ "id": 2, "method": "hooks/list", "params": { "cwds": [cwd] } }),
    ] {
        writeln!(stdin, "{message}").unwrap();
    }
    let (sender, answers) = mpsc::channel();
    let stdout = server.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&line)
                && value["id"] == 2
            {
                let _ = sender.send(value);
                return;
            }
        }
    });
    let answer = answers
        .recv_timeout(Duration::from_secs(30))
        .expect("codex app-server did not answer hooks/list");
    let _ = server.kill();
    let _ = server.wait();

    let hooks = answer["result"]["data"][0]["hooks"].as_array().unwrap().clone();
    println!("--- codex sees {} hooks", hooks.len());
    let mut states = Vec::new();
    for hook in &hooks {
        println!(
            "{} source={} trust={} timeout={}s command={}",
            hook["key"], hook["source"], hook["trustStatus"], hook["timeoutSec"], hook["command"]
        );
        states.push(format!("{}={{trusted_hash={}}}", hook["key"], hook["currentHash"]));
    }
    println!(
        "--- warnings {} errors {}",
        answer["result"]["data"][0]["warnings"], answer["result"]["data"][0]["errors"]
    );
    let ours = hooks.iter().filter(|hook| hook["source"] == "sessionFlags").count();
    assert_eq!(
        ours, 8,
        "every event molf subscribes to must be a hook Codex recognises"
    );
    assert_eq!(
        hooks.len(),
        ours + USER_HOOK_EVENTS.len(),
        "and the project's own hooks must still be there next to them"
    );
    // serde_json prints a string the way TOML reads a basic string.
    format!("hooks.state={{{}}}", states.join(","))
}
