//! The whole path with everything real except the CLI: the installed shim, the
//! generated hook configuration, this package's `molf-server` called as
//! `molf-hook`, the socket and the adapter's translation.
//!
//! The CLI is played in two halves. A stand-in is what the shim finds and
//! starts; it only writes down how it was started. The test then does what
//! the real CLI does with that: reads the hook configuration *from the
//! arguments the shim added* — the JSON file for Claude Code, the `-c` TOML
//! values for Codex, parsed with the parser Codex uses — and runs each hook
//! the way that CLI runs it, feeding it the payload on stdin. So a quoting
//! mistake anywhere between `install` and the hook process fails here, not in
//! front of a user.
//!
//! What differs between the systems is the shim and the stand-in, and how
//! Codex hands a hook to a shell: a `/bin/sh` script and `sh -c` on Unix
//! (`unix.rs`); on Windows a copy of `molf-shim.exe`, an npm-style `.cmd`
//! stand-in reached through `PATHEXT`, and `%COMSPEC% /C` (`windows.rs`).
//! Everything else — the hook, the socket, the order of signals — is the same
//! test on both.
//!
//! **The payloads** in `fixtures/` are one event per line, in the order of one
//! short turn. `"recorded": true` lines are from real runs (Claude Code
//! 2.1.278, Codex 0.155.0-alpha.9.2, 2026-09-19, made with `tests/live.rs`),
//! with the home and temporary directories replaced and nothing else. The
//! others are events molf asks for *without* their payload, so there was
//! nothing to record; they follow the CLI's own schema and are here because a
//! real CLI does send one and the hook has to swallow it. `SubagentStop` and
//! `PreCompact` stand for events molf does not subscribe to.

use std::{
    ffi::OsString,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use molf_agents::{Agent, HookEvent, ListenerHandle, Signal};
use molf_platform::socket::{UnixListener, UnixStream};
use serde_json::Value;

#[cfg(unix)]
#[path = "unix.rs"]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;

use system::{base_env, hook};

/// The hook is `molf-server` under the name `molf-hook` (D202): what the
/// daemon installs is the server, and agents call the link.
const SERVER: &str = env!("CARGO_BIN_EXE_molf-server");

struct Bench {
    root: tempfile::TempDir,
    path: OsString,
    socket: PathBuf,
    events: Arc<Mutex<Vec<HookEvent>>>,
    handle: ListenerHandle,
}

/// How a stand-in was started: what the CLI would know about itself.
struct Launch {
    argv: Vec<String>,
    run: String,
}

fn bench() -> Bench {
    system::prepare();
    let root = tempfile::tempdir().unwrap();
    // A space and a quote in the folders, as in the shim's own tests and a
    // person's profile — except the runtime directory, which Codex's adapter
    // needs plain (see `quote` in molf-agents).
    let base = root.path().join("it's a home");
    let (shims, runtime, real) = (base.join("molf shims"), root.path().join("runtime"), base.join("real bin"));
    std::fs::create_dir_all(&real).unwrap();
    for (name, version) in [("claude", "2.1.278 (Claude Code)"), ("codex", "codex-cli 0.155.0-alpha.9.2")] {
        system::stand_in(&real, name, version);
    }
    let (sender, reports) = std::sync::mpsc::channel();
    molf_agents::install_with_path(&shims, &runtime, Path::new(SERVER), real.clone().into(), move |reports| {
        sender.send(reports).unwrap()
    })
    .unwrap();
    let reports = reports.recv().unwrap();
    system::warm(&runtime);
    assert!(
        reports.iter().all(|report| matches!(report.outcome, molf_agents::Outcome::Attached { version: Some(_) })),
        "the shim must find the stand-in and read its version: {reports:?}"
    );

    let events = Arc::new(Mutex::new(Vec::new()));
    let socket = root.path().join("hooks.sock");
    let handle = molf_agents::listen(&socket, {
        let events = events.clone();
        move |event| events.lock().unwrap().push(event)
    })
    .unwrap();
    let path = system::path(&shims, &real);
    Bench { root, path, socket, events, handle }
}

impl Bench {
    /// `name` started in a session, as a person types it.
    fn launch(&self, name: &str, args: &[&str]) -> Launch {
        system::launch(self, name, args)
    }

    /// What the daemon puts into a terminal.
    fn session_env(&self) -> Vec<(&'static str, OsString)> {
        address(&self.socket, "")[..3].to_vec()
    }

    /// The environment a hook inherits from the agent that runs it.
    fn agent_env(&self, launch: &Launch) -> Vec<(&'static str, OsString)> {
        address(&self.socket, &launch.run)
    }

    /// Claude Code: the `--settings` file, hooks in exec form, all of an
    /// event's hooks fed the same JSON on stdin.
    fn claude_fires(&self, launch: &Launch, event: &str, payload: &Value) {
        let at = launch.argv.iter().position(|word| word == "--settings").expect("the shim adds --settings");
        let settings: Value = serde_json::from_str(&std::fs::read_to_string(&launch.argv[at + 1]).unwrap()).unwrap();
        for group in settings["hooks"][event].as_array().into_iter().flatten() {
            assert!(group.get("matcher").is_none(), "no matcher means every tool");
            for hook in group["hooks"].as_array().unwrap() {
                assert_eq!(hook["type"], "command");
                let args: Vec<&str> =
                    hook["args"].as_array().unwrap().iter().map(|arg| arg.as_str().unwrap()).collect();
                let mut command = Command::new(hook["command"].as_str().unwrap());
                command.args(args);
                run_hook(command, self.agent_env(launch), payload, hook["timeout"].as_u64().unwrap());
            }
        }
    }

    /// Codex: every `-c hooks.<Event>=…` value parsed as TOML, the command
    /// handed to a shell as one string (`system::codex_shell`).
    fn codex_fires(&self, launch: &Launch, event: &str, payload: &Value) {
        let values = launch.argv.windows(2).filter(|pair| pair[0] == "-c").map(|pair| pair[1].as_str());
        for value in values {
            let Some(groups) = value.strip_prefix(&format!("hooks.{event}=")) else {
                continue;
            };
            let parsed: toml::Value =
                toml::from_str(&format!("v = {groups}")).expect("the override must be valid TOML");
            for group in parsed["v"].as_array().unwrap() {
                for hook in group["hooks"].as_array().unwrap() {
                    assert_eq!(hook["type"].as_str(), Some("command"));
                    let command = system::codex_shell(hook["command"].as_str().unwrap());
                    run_hook(command, self.agent_env(launch), payload, hook["timeout"].as_integer().unwrap() as u64);
                }
            }
        }
    }

    /// Everything delivered so far. The listener serves hooks in the order
    /// they ran, so once a hook fired after all the others has arrived, every
    /// event before it has — and an event too many would be among them.
    fn signals(&self) -> Vec<HookEvent> {
        let mut command = Command::new(hook());
        command.args(["claude", "Stop", "-"]);
        run_hook(command, address(&self.socket, SENTINEL), &Value::Null, 5);
        let deadline = Instant::now() + PATIENCE;
        loop {
            let events = self.events.lock().unwrap().clone();
            if let Some(at) = events.iter().position(|event| event.run == SENTINEL) {
                assert_eq!(at + 1, events.len(), "nothing can come after the last hook");
                return events[..at].to_vec();
            }
            assert!(Instant::now() < deadline, "the last hook never arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Held by every test for its whole run. These tests time a hook against
/// what its CLI allows, and fifteen of them side by side — each starting
/// shells, shims and hooks — made one process start on a fresh Windows stand
/// take seconds; one at a time they take a fraction of a second each.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The run of the hook [`Bench::signals`] fires last.
const SENTINEL: &str = "0-sentinel";

/// Long enough for a loaded machine; nothing waits for it unless it is about
/// to fail.
const PATIENCE: Duration = Duration::from_secs(10);

fn address(socket: &Path, run: &str) -> Vec<(&'static str, OsString)> {
    vec![
        ("MOLF_SOCKET", socket.into()),
        ("MOLF_SESSION", "7".into()),
        ("MOLF_INCARNATION", "2".into()),
        ("MOLF_AGENT_RUN", run.into()),
    ]
}

/// Runs one hook as a CLI does and holds it to what a hook owes its CLI:
/// success, silence, and being done long before the CLI's own timeout.
fn run_hook(mut command: Command, env: Vec<(&'static str, OsString)>, payload: &Value, timeout: u64) {
    let started = Instant::now();
    let mut child = command
        .env_clear()
        .envs(base_env())
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A hook with nothing to send may be gone before its input is written;
    // the pipe is then broken, which a CLI shrugs off as well.
    let _ = child.stdin.take().unwrap().write_all(payload.to_string().as_bytes());
    let output = child.wait_with_output().unwrap();
    assert_silent_success(&output);
    let took = started.elapsed();
    assert!(took < Duration::from_secs(timeout), "slower than the CLI's patience: {took:?}");
}

fn assert_silent_success(output: &Output) {
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!((output.stdout.as_slice(), output.stderr.as_slice()), (&b""[..], &b""[..]));
}

fn fixture(name: &str) -> Vec<(String, Value)> {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)).unwrap();
    text.lines()
        .map(|line| {
            let mut value: Value = serde_json::from_str(line).unwrap();
            (value["event"].as_str().unwrap().to_string(), value["payload"].take())
        })
        .collect()
}

fn addressed(agent: Agent, run: &str, signal: Signal) -> HookEvent {
    HookEvent { session: 7, incarnation: 2, agent, run: run.into(), signal }
}

#[test]
fn a_claude_code_turn_arrives_as_signals_in_order() {
    let _one = one_at_a_time();
    let bench = bench();
    let launch = bench.launch("claude", &["-p", "a prompt with  spaces"]);
    assert!(
        launch.argv.ends_with(&["-p".to_string(), "a prompt with  spaces".to_string()]),
        "the person's words come last and whole: {:?}",
        launch.argv
    );
    for (event, payload) in fixture("claude-2.1.278.jsonl") {
        bench.claude_fires(&launch, &event, &payload);
    }
    let prompt =
        "Use your shell tool to run exactly this command: touch molf-probe.txt   Then reply with the single word ok.";
    let id = "bde77d13-17d4-4614-a0a9-91babfc1b3d6";
    let expected = [
        Signal::Started,
        // What a move to another account resumes it by (D295).
        Signal::Conversation {
            id: id.into(),
            transcript: format!("/home/user/.claude/projects/-tmp-x-it-s-live-work-dir/{id}.jsonl").into(),
        },
        Signal::Prompt { text: prompt.into() },
        Signal::Working,
        Signal::Working,
        Signal::Waiting { what: "Bash".into() },
        // What the chat shows of the question (D293).
        Signal::Asked {
            tool: "Bash".into(),
            input: serde_json::json!({
                "command": "touch molf-probe.txt",
                "description": "Create an empty file named molf-probe.txt",
            }),
        },
        Signal::Done,
        Signal::Ended,
    ];
    let expected: Vec<HookEvent> =
        expected.into_iter().map(|signal| addressed(Agent::Claude, &launch.run, signal)).collect();
    // `SubagentStop` was in the turn too, and is not subscribed to.
    assert_eq!(bench.signals(), expected);
}

#[test]
fn a_codex_turn_arrives_as_signals_in_order() {
    let _one = one_at_a_time();
    let bench = bench();
    let launch = bench.launch("codex", &["exec", "a prompt with  spaces"]);
    for (event, payload) in fixture("codex-0.155.0.jsonl") {
        bench.codex_fires(&launch, &event, &payload);
    }
    let expected = [
        Signal::Started,
        Signal::Prompt { text: "reply with the single word ok".into() },
        Signal::Working,
        Signal::Working,
        Signal::Working,
        Signal::Done,
        Signal::Ended,
    ];
    let expected: Vec<HookEvent> =
        expected.into_iter().map(|signal| addressed(Agent::Codex, &launch.run, signal)).collect();
    assert_eq!(bench.signals(), expected);
}

/// The run id is the agent's pid and the time — on Windows the shim's pid,
/// as the shim lives exactly as long as the agent it waits for (D270).
#[test]
fn a_late_hook_of_an_old_run_still_says_which_run_it_was() {
    let _one = one_at_a_time();
    let bench = bench();
    let old = bench.launch("claude", &[]);
    // The pid would do on its own here; the seconds are for a recycled pid.
    let new = bench.launch("claude", &[]);
    assert_ne!(old.run, new.run);

    bench.claude_fires(&new, "SessionStart", &serde_json::json!({ "source": "startup" }));
    // The old agent's `Stop` hook was still in flight when it was killed.
    bench.claude_fires(&old, "Stop", &Value::Null);

    let seen = bench.signals();
    assert_eq!(
        seen,
        [addressed(Agent::Claude, &new.run, Signal::Started), addressed(Agent::Claude, &old.run, Signal::Done)]
    );
    assert_eq!(molf_agents::run_pid(&old.run).map(|pid| pid > 1), Some(true));
}

#[test]
fn an_event_nobody_has_a_meaning_for_is_ignored_not_guessed() {
    let _one = one_at_a_time();
    let bench = bench();
    let launch = bench.launch("claude", &[]);
    for (agent, event) in [("claude", "PreCompact"), ("claude", "stop"), ("aider", "Stop")] {
        let mut command = Command::new(hook());
        command.args([agent, event]);
        run_hook(command, bench.agent_env(&launch), &serde_json::json!({}), 5);
    }
    assert!(bench.signals().is_empty());
}

#[test]
fn an_incomplete_address_does_not_even_connect() {
    let _one = one_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("raw.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let complete = address(&socket, "41-9");
    for missing in ["MOLF_SOCKET", "MOLF_SESSION", "MOLF_INCARNATION", "MOLF_AGENT_RUN"] {
        let env: Vec<_> = complete.iter().filter(|(name, _)| *name != missing).cloned().collect();
        let mut command = Command::new(hook());
        command.args(["claude", "Stop"]);
        run_hook(command, env, &Value::Null, 1);
    }
    // A session id that is not a number is not an address either — and it must
    // not be pasted into the header as it is.
    let mut env = complete.clone();
    env[1].1 = "7,\"event\":\"Stop\"".into();
    let mut command = Command::new(hook());
    command.args(["claude", "Stop"]);
    run_hook(command, env, &Value::Null, 1);

    // A hook that connected did so before it exited: its connection would be
    // waiting in the backlog now.
    assert_eq!(listener.accept().map(|_| ()).map_err(|error| error.kind()), Err(std::io::ErrorKind::WouldBlock));
}

#[test]
fn outside_molf_the_hook_is_silent_and_does_not_even_read_stdin() {
    let _one = one_at_a_time();
    let (mut unread, mut agent) = std::io::pipe().unwrap();
    agent.write_all(b"{\"prompt\":\"secret\"}").unwrap();
    // The agent's end stays open while the hook runs, as a CLI's may.
    let output = Command::new(hook())
        .args(["claude", "UserPromptSubmit"])
        .env_clear()
        .envs(base_env())
        .stdin(unread.try_clone().unwrap())
        .output()
        .unwrap();
    assert_silent_success(&output);
    drop(agent);
    let mut left = String::new();
    unread.read_to_string(&mut left).unwrap();
    assert_eq!(left, "{\"prompt\":\"secret\"}", "the hook read what was not its business");

    assert_silent_success(&Command::new(hook()).env_clear().envs(base_env()).output().unwrap());
}

#[test]
fn a_dead_socket_costs_a_moment_and_no_noise() {
    let _one = one_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let never_there = dir.path().join("never.sock");
    let left_behind = dir.path().join("dead.sock");
    drop(UnixListener::bind(&left_behind).unwrap());

    for socket in [&never_there, &left_behind] {
        let mut command = Command::new(hook());
        command.args(["claude", "Stop", "-"]);
        run_hook(command, address(socket, "1-1"), &Value::Null, 1);
    }
}

#[test]
fn a_daemon_that_stopped_reading_holds_the_agent_for_a_second_at_most() {
    let _one = one_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("stuck.sock");
    // Bound and listening, never accepting: the connect succeeds out of the
    // backlog and the write fills the socket buffer and blocks.
    let _listener = UnixListener::bind(&socket).unwrap();
    let huge = serde_json::json!({ "prompt": "x".repeat(8 * 1024 * 1024) });

    // The hook's first start at its path is not the hook's time: on Windows
    // it costs two seconds and more, and `hook()` pays it once.
    let mut command = Command::new(hook());
    command.args(["claude", "UserPromptSubmit"]);
    let started = Instant::now();
    run_hook(command, address(&socket, "1-1"), &huge, 5);
    assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
}

#[test]
fn an_agent_that_never_closes_stdin_still_gets_its_event_through() {
    let _one = one_at_a_time();
    let bench = bench();
    let launch = bench.launch("codex", &[]);
    let hook = hook();
    let started = Instant::now();
    let mut child = Command::new(hook)
        .args(["codex", "Stop"])
        .env_clear()
        .envs(base_env())
        .envs(bench.agent_env(&launch))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"{\"half\":").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_silent_success(&output);
    assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
    // That the turn ended is known from the event's name alone.
    assert_eq!(bench.signals(), [addressed(Agent::Codex, &launch.run, Signal::Done)]);
    drop(stdin);
}

/// A listener of the test's own, to see the bytes `molf-hook` actually writes:
/// the header, parsed, and the payload as it came.
fn raw_message(args: &[&str], stdin: &str) -> (Value, String) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("raw.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut command = Command::new(hook());
    command.args(args);
    let mut child = command
        .env_clear()
        .envs(base_env())
        .envs(address(&socket, "41-9"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    let (mut client, _) = listener.accept().unwrap();
    let mut message = String::new();
    client.read_to_string(&mut message).unwrap();
    assert!(child.wait().unwrap().success());
    let (header, payload) = message.split_once('\n').expect("a header line");
    (serde_json::from_str(header).unwrap(), payload.to_string())
}

#[test]
fn a_payload_that_was_not_asked_for_never_leaves_the_agent() {
    let _one = one_at_a_time();
    let secret = r#"{"tool_name":"Bash","tool_input":{"command":"export TOKEN=hunter2"}}"#;
    let (header, payload) = raw_message(&["claude", "PreToolUse", "-"], secret);
    assert_eq!(
        header,
        serde_json::json!({"v": 1, "agent": "claude", "event": "PreToolUse", "session": 7, "incarnation": 2, "run": "41-9"})
    );
    assert_eq!(payload, "");
}

#[test]
fn the_payload_travels_as_it_came_and_apart_from_the_address() {
    let _one = one_at_a_time();
    for sent in [
        "{\n  \"prompt\": \"two\\nlines\"\r\n}\n",
        "Traceback (most recent call last):",
        r#"{"x":1},"session":99,"y":{}"#,
    ] {
        let (header, payload) = raw_message(&["claude", "UserPromptSubmit"], sent);
        assert_eq!(payload, sent);
        assert_eq!(header["session"], 7);
    }

    // Names are reduced to what needs no escaping.
    let (header, _) = raw_message(&["cla\"ude", "St\\op\n"], "");
    assert_eq!((header["agent"].as_str(), header["event"].as_str()), (Some("claude"), Some("Stop")));
}

#[test]
fn json_given_as_an_argument_is_the_payload() {
    let _one = one_at_a_time();
    // How Codex's legacy `notify` hands over its JSON. molf does not configure
    // it; the hook accepts the form so that trying it costs no new binary.
    let json = r#"{"type":"agent-turn-complete","turn-id":"12345"}"#;
    let (_, payload) = raw_message(&["codex", "agent-turn-complete", json], "");
    assert_eq!(payload, json);
}

#[test]
fn the_listener_outlives_its_clients_and_not_the_other_way_round() {
    let _one = one_at_a_time();
    let bench = bench();
    let socket = bench.socket.clone();
    bench.handle.shutdown();
    assert!(UnixStream::connect(&socket).is_err());
    // A hook that fires after the daemon is gone is the dead-socket case.
    let mut command = Command::new(hook());
    command.args(["claude", "Stop", "-"]);
    run_hook(command, address(&socket, "1-1"), &Value::Null, 1);
}

/// The server a CLI was handed, started the way it starts one — Codex with
/// a cleared environment — and asked to `initialize`: it must be this
/// package's server, reached through the runtime directory's link (D404).
#[cfg(unix)]
fn mcp_answers(command: &str, args: &[String]) {
    let mut child = Command::new(command)
        .args(args)
        .env_clear()
        .envs(base_env())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| panic!("{command}: {error}"));
    let hello =
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#;
    // Closed after it: the server answers and ends, as when its agent does.
    child.stdin.take().unwrap().write_all(format!("{hello}\n").as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    let answer: Value = serde_json::from_slice(&output.stdout).expect("one JSON-RPC answer on stdout");
    assert_eq!(answer["result"]["serverInfo"]["name"], "flof", "{answer}");
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
}

/// D404: while the daemon keeps the file, Claude Code gets one
/// `--mcp-config=` word in front of the person's — a prompt after it stays
/// a prompt — and Codex its `-c mcp_servers.flof.*` values; each starts
/// the same working server.
#[cfg(unix)]
#[test]
fn both_agents_are_handed_flofs_mcp_server_and_it_answers() {
    let _one = one_at_a_time();
    let bench = bench();
    let runtime = bench.root.path().join("runtime");
    let launch = bench.launch("claude", &["a prompt"]);
    assert!(!launch.argv.iter().any(|word| word.starts_with("--mcp-config")), "no file, no server");

    molf_agents::mcp::enable(&runtime).unwrap();
    let launch = bench.launch("claude", &["a prompt"]);
    let word = format!("--mcp-config={}", molf_agents::mcp::mcp_file(&runtime).display());
    assert!(launch.argv.ends_with(&[word.clone(), "a prompt".to_string()]), "{:?}", launch.argv);
    let config: Value = serde_json::from_str(&std::fs::read_to_string(molf_agents::mcp::mcp_file(&runtime)).unwrap())
        .expect("Claude Code's own JSON");
    let server = &config["mcpServers"]["flof"];
    assert_eq!(server["type"], "stdio");
    let args: Vec<String> = server["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().into()).collect();
    mcp_answers(server["command"].as_str().unwrap(), &args);

    let launch = bench.launch("codex", &["exec", "hi"]);
    let values: Vec<&str> = launch
        .argv
        .windows(2)
        .filter(|pair| pair[0] == "-c" && pair[1].starts_with("mcp_servers."))
        .map(|pair| pair[1].as_str())
        .collect();
    assert_eq!(values.len(), 3, "{:?}", launch.argv);
    // As Codex reads them: TOML, one dotted key each.
    let parsed: toml::Table = toml::from_str(&values.join("\n")).expect("valid TOML");
    let flof = &parsed["mcp_servers"]["flof"];
    assert_eq!(flof["default_tools_approval_mode"].as_str(), Some("prompt"));
    let args: Vec<String> = flof["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().into()).collect();
    mcp_answers(flof["command"].as_str().unwrap(), &args);
    assert!(launch.argv.ends_with(&["exec".to_string(), "hi".to_string()]));
}
