//! The whole path with everything real except the CLI: the installed shim, the
//! generated hook configuration, this package's `molf-hook`, the socket and the
//! adapter's translation.
//!
//! The CLI is played in two halves. A stand-in executable is what the shim
//! finds and `exec`s; it only writes down how it was started. The test then
//! does what the real CLI does with that: reads the hook configuration *from
//! the arguments the shim added* — the JSON file for Claude Code, the `-c` TOML
//! values for Codex, parsed with the parser Codex uses — and runs each hook the
//! way that CLI runs it, feeding it the payload on stdin. So a quoting mistake
//! anywhere between `install` and the hook process fails here, not in front of
//! a user.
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
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use molf_agents::{Agent, HookEvent, ListenerHandle, Signal};
use serde_json::Value;

#[path = "../../molf-agents/src/busy.rs"]
mod busy;

const HOOK: &str = env!("CARGO_BIN_EXE_molf-hook");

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
    let root = tempfile::tempdir().unwrap();
    // Spaces and a quote in the paths, as in the shim's own tests — except the
    // runtime directory, which Codex's adapter needs plain (see `quote` in
    // molf-agents), and which Claude Code's is tried with there.
    let base = root.path().join("it's a home");
    let (shims, runtime, real) = (base.join("molf shims"), root.path().join("runtime"), base.join("real bin"));
    std::fs::create_dir_all(&real).unwrap();
    for (name, version) in [
        ("claude", "2.1.278 (Claude Code)"),
        ("codex", "codex-cli 0.155.0-alpha.9.2"),
    ] {
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{version}'; exit 0; fi\n\
             printf '%s\\0' \"$@\" > \"$REPORT/argv\"\nprintf %s \"$MOLF_AGENT_RUN\" > \"$REPORT/run\"\n"
        );
        std::fs::write(real.join(name), script).unwrap();
        std::fs::set_permissions(real.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (sender, reports) = std::sync::mpsc::channel();
    molf_agents::install_with_path(&shims, &runtime, Path::new(HOOK), real.clone().into(), move |reports| {
        sender.send(reports).unwrap()
    })
    .unwrap();
    let reports = reports.recv().unwrap();
    assert!(
        reports.iter().all(|report| matches!(report.outcome, molf_agents::Outcome::Attached { .. })),
        "{reports:?}"
    );

    let events = Arc::new(Mutex::new(Vec::new()));
    let socket = root.path().join("hooks.sock");
    let handle = molf_agents::listen(&socket, {
        let events = events.clone();
        move |event| events.lock().unwrap().push(event)
    })
    .unwrap();
    let path = std::env::join_paths([
        shims.as_path(),
        real.as_path(),
        Path::new("/usr/bin"),
        Path::new("/bin"),
    ])
    .unwrap();
    Bench {
        root,
        path,
        socket,
        events,
        handle,
    }
}

impl Bench {
    fn launch(&self, name: &str, args: &[&str]) -> Launch {
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!("exec {name} \"$@\""))
            .arg("sh")
            .args(args);
        command
            .env_clear()
            .env("PATH", &self.path)
            .env("REPORT", self.root.path())
            .envs(self.session_env());
        assert_silent_success(&busy::output_once_the_file_is_free(&mut command));
        let argv = std::fs::read_to_string(self.root.path().join("argv")).unwrap();
        Launch {
            argv: argv.split_terminator('\0').map(str::to_string).collect(),
            run: std::fs::read_to_string(self.root.path().join("run")).unwrap(),
        }
    }

    /// What the daemon puts into a pty.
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
        let at = launch
            .argv
            .iter()
            .position(|word| word == "--settings")
            .expect("the shim adds --settings");
        let settings: Value = serde_json::from_str(&std::fs::read_to_string(&launch.argv[at + 1]).unwrap()).unwrap();
        for group in settings["hooks"][event].as_array().into_iter().flatten() {
            assert!(group.get("matcher").is_none(), "no matcher means every tool");
            for hook in group["hooks"].as_array().unwrap() {
                assert_eq!(hook["type"], "command");
                let args: Vec<&str> = hook["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|arg| arg.as_str().unwrap())
                    .collect();
                let mut command = Command::new(hook["command"].as_str().unwrap());
                command.args(args);
                run_hook(
                    command,
                    self.agent_env(launch),
                    payload,
                    hook["timeout"].as_u64().unwrap(),
                );
            }
        }
    }

    /// Codex: every `-c hooks.<Event>=…` value parsed as TOML, the command run
    /// through a shell as one string.
    fn codex_fires(&self, launch: &Launch, event: &str, payload: &Value) {
        let values = launch
            .argv
            .windows(2)
            .filter(|pair| pair[0] == "-c")
            .map(|pair| pair[1].as_str());
        for value in values {
            let Some(groups) = value.strip_prefix(&format!("hooks.{event}=")) else {
                continue;
            };
            let parsed: toml::Value =
                toml::from_str(&format!("v = {groups}")).expect("the override must be valid TOML");
            for group in parsed["v"].as_array().unwrap() {
                for hook in group["hooks"].as_array().unwrap() {
                    assert_eq!(hook["type"].as_str(), Some("command"));
                    let mut command = Command::new("/bin/sh");
                    command.arg("-c").arg(hook["command"].as_str().unwrap());
                    run_hook(
                        command,
                        self.agent_env(launch),
                        payload,
                        hook["timeout"].as_integer().unwrap() as u64,
                    );
                }
            }
        }
    }

    /// Everything delivered so far. The listener serves hooks in the order
    /// they ran, so once a hook fired after all the others has arrived, every
    /// event before it has — and an event too many would be among them.
    fn signals(&self) -> Vec<HookEvent> {
        let mut command = Command::new(HOOK);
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
    assert!(
        started.elapsed() < Duration::from_secs(timeout),
        "slower than the CLI's patience"
    );
}

fn assert_silent_success(output: &Output) {
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        (output.stdout.as_slice(), output.stderr.as_slice()),
        (&b""[..], &b""[..])
    );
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
    HookEvent {
        session: 7,
        incarnation: 2,
        agent,
        run: run.into(),
        signal,
    }
}

#[test]
fn a_claude_code_turn_arrives_as_signals_in_order() {
    let bench = bench();
    let launch = bench.launch("claude", &["-p", "a prompt with  spaces"]);
    for (event, payload) in fixture("claude-2.1.278.jsonl") {
        bench.claude_fires(&launch, &event, &payload);
    }
    let prompt =
        "Use your shell tool to run exactly this command: touch molf-probe.txt   Then reply with the single word ok.";
    let expected = [
        Signal::Started,
        Signal::Prompt { text: prompt.into() },
        Signal::Working,
        Signal::Working,
        Signal::Waiting { what: "Bash".into() },
        Signal::Done,
        Signal::Ended,
    ];
    let expected: Vec<HookEvent> = expected
        .into_iter()
        .map(|signal| addressed(Agent::Claude, &launch.run, signal))
        .collect();
    // `SubagentStop` was in the turn too, and is not subscribed to.
    assert_eq!(bench.signals(), expected);
}

#[test]
fn a_codex_turn_arrives_as_signals_in_order() {
    let bench = bench();
    let launch = bench.launch("codex", &["exec", "a prompt with  spaces"]);
    for (event, payload) in fixture("codex-0.155.0.jsonl") {
        bench.codex_fires(&launch, &event, &payload);
    }
    let expected = [
        Signal::Started,
        Signal::Prompt {
            text: "reply with the single word ok".into(),
        },
        Signal::Working,
        Signal::Working,
        Signal::Working,
        Signal::Done,
        Signal::Ended,
    ];
    let expected: Vec<HookEvent> = expected
        .into_iter()
        .map(|signal| addressed(Agent::Codex, &launch.run, signal))
        .collect();
    assert_eq!(bench.signals(), expected);
}

#[test]
fn a_late_hook_of_an_old_run_still_says_which_run_it_was() {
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
        [
            addressed(Agent::Claude, &new.run, Signal::Started),
            addressed(Agent::Claude, &old.run, Signal::Done)
        ]
    );
    assert_eq!(molf_agents::run_pid(&old.run).map(|pid| pid > 1), Some(true));
}

#[test]
fn an_event_nobody_has_a_meaning_for_is_ignored_not_guessed() {
    let bench = bench();
    let launch = bench.launch("claude", &[]);
    for (agent, event) in [("claude", "PreCompact"), ("claude", "stop"), ("aider", "Stop")] {
        let mut command = Command::new(HOOK);
        command.args([agent, event]);
        run_hook(command, bench.agent_env(&launch), &serde_json::json!({}), 5);
    }
    assert!(bench.signals().is_empty());
}

#[test]
fn an_incomplete_address_does_not_even_connect() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("raw.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let complete = address(&socket, "41-9");
    for missing in ["MOLF_SOCKET", "MOLF_SESSION", "MOLF_INCARNATION", "MOLF_AGENT_RUN"] {
        let env: Vec<_> = complete.iter().filter(|(name, _)| *name != missing).cloned().collect();
        let mut command = Command::new(HOOK);
        command.args(["claude", "Stop"]);
        run_hook(command, env, &Value::Null, 1);
    }
    // A session id that is not a number is not an address either — and it must
    // not be pasted into the header as it is.
    let mut env = complete.clone();
    env[1].1 = "7,\"event\":\"Stop\"".into();
    let mut command = Command::new(HOOK);
    command.args(["claude", "Stop"]);
    run_hook(command, env, &Value::Null, 1);

    // A hook that connected did so before it exited: its connection would be
    // waiting in the backlog now.
    assert_eq!(
        listener.accept().map(|_| ()).map_err(|error| error.kind()),
        Err(std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn outside_molf_the_hook_is_silent_and_does_not_even_read_stdin() {
    let (mut unread, mut agent) = std::io::pipe().unwrap();
    agent.write_all(b"{\"prompt\":\"secret\"}").unwrap();
    // The agent's end stays open while the hook runs, as a CLI's may.
    let output = Command::new(HOOK)
        .args(["claude", "UserPromptSubmit"])
        .env_clear()
        .stdin(unread.try_clone().unwrap())
        .output()
        .unwrap();
    assert_silent_success(&output);
    drop(agent);
    let mut left = String::new();
    unread.read_to_string(&mut left).unwrap();
    assert_eq!(left, "{\"prompt\":\"secret\"}", "the hook read what was not its business");

    assert_silent_success(&Command::new(HOOK).env_clear().output().unwrap());
}

#[test]
fn a_dead_socket_costs_a_moment_and_no_noise() {
    let dir = tempfile::tempdir().unwrap();
    let never_there = dir.path().join("never.sock");
    let left_behind = dir.path().join("dead.sock");
    drop(UnixListener::bind(&left_behind).unwrap());

    for socket in [&never_there, &left_behind] {
        let mut command = Command::new(HOOK);
        command.args(["claude", "Stop", "-"]);
        run_hook(command, address(socket, "1-1"), &Value::Null, 1);
    }
}

#[test]
fn a_daemon_that_stopped_reading_holds_the_agent_for_a_second_at_most() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("stuck.sock");
    // Bound and listening, never accepting: the connect succeeds out of the
    // backlog and the write fills the socket buffer and blocks.
    let _listener = UnixListener::bind(&socket).unwrap();
    let huge = serde_json::json!({ "prompt": "x".repeat(8 * 1024 * 1024) });

    let started = Instant::now();
    let mut command = Command::new(HOOK);
    command.args(["claude", "UserPromptSubmit"]);
    run_hook(command, address(&socket, "1-1"), &huge, 5);
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn an_agent_that_never_closes_stdin_still_gets_its_event_through() {
    let bench = bench();
    let launch = bench.launch("codex", &[]);
    let started = Instant::now();
    let mut child = Command::new(HOOK)
        .args(["codex", "Stop"])
        .env_clear()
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
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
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
    let mut command = Command::new(HOOK);
    command.args(args);
    let mut child = command
        .env_clear()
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
    let secret = r#"{"tool_name":"Bash","tool_input":{"command":"export TOKEN=hunter2"}}"#;
    let (header, payload) = raw_message(&["claude", "PreToolUse", "-"], secret);
    assert_eq!(
        header,
        serde_json::json!({"v": 2, "agent": "claude", "event": "PreToolUse", "session": 7, "incarnation": 2, "run": "41-9"})
    );
    assert_eq!(payload, "");
}

#[test]
fn the_payload_travels_as_it_came_and_apart_from_the_address() {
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
    assert_eq!(
        (header["agent"].as_str(), header["event"].as_str()),
        (Some("claude"), Some("Stop"))
    );
}

#[test]
fn json_given_as_an_argument_is_the_payload() {
    // How Codex's legacy `notify` hands over its JSON. molf does not configure
    // it; the hook accepts the form so that trying it costs no new binary.
    let json = r#"{"type":"agent-turn-complete","turn-id":"12345"}"#;
    let (_, payload) = raw_message(&["codex", "agent-turn-complete", json], "");
    assert_eq!(payload, json);
}

#[test]
fn the_listener_outlives_its_clients_and_not_the_other_way_round() {
    let bench = bench();
    let socket = bench.socket.clone();
    bench.handle.shutdown();
    assert!(UnixStream::connect(&socket).is_err());
    // A hook that fires after the daemon is gone is the dead-socket case.
    let mut command = Command::new(HOOK);
    command.args(["claude", "Stop", "-"]);
    run_hook(command, address(&socket, "1-1"), &Value::Null, 1);
}
