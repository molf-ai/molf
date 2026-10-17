//! `end_to_end.rs` on Windows: everything real except the CLI — the shim (a
//! copy of `molf-shim.exe` under the CLI's name, its settings beside it), the
//! generated hook configuration, `molf-hook.exe` (a hard link to this
//! package's `molf-server.exe`), the socket and the adapter's translation.
//!
//! The stand-in CLI is a `.cmd` file, because that is what npm puts on `PATH`
//! for both Claude Code and Codex: the shim has to find it through `PATHEXT`
//! and hand it arguments through `cmd.exe`, where a quote too many exposes
//! the rest of the line to the shell. The stand-in writes down its raw
//! argument tail; the test splits it as the C runtime of `node.exe` behind
//! the npm script would, then runs each hook the way that CLI runs it:
//! Claude Code in exec form, Codex as one string through `%COMSPEC% /C`
//! (`codex-rs/hooks/src/engine/command_runner.rs`).
//!
//! `molf-shim.exe` must lie beside `molf-server.exe`, where the daemon looks
//! for it. Cargo builds another package's program for that package's tests
//! only, so the first bench builds it, as the live layer builds the window.

#![cfg(windows)]

use std::{
    ffi::OsString,
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use molf_agents::{Agent, HookEvent, ListenerHandle, Signal};
use serde_json::Value;

const SERVER: &str = env!("CARGO_BIN_EXE_molf-server");

/// `molf-hook.exe` for the hooks a test runs by hand. A hard link, as the
/// daemon makes it: a symlink needs Developer Mode.
fn hook() -> &'static Path {
    static LINK: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("hook-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("molf-hook.exe");
        let _ = std::fs::remove_file(&link);
        if std::fs::hard_link(SERVER, &link).is_err() {
            std::fs::copy(SERVER, &link).unwrap();
        }
        // The first start of a program at a new path costs Windows a second
        // and more (measured on the stand: 1.6 s to `CreateProcess`, 10 ms
        // for the hook itself). The daemon makes its link once and agents
        // call it thousands of times; the tests time the hook, not that.
        let _ = Command::new(&link).env_clear().output();
        link
    });
    &LINK
}

struct Bench {
    root: tempfile::TempDir,
    path: OsString,
    socket: PathBuf,
    events: Arc<Mutex<Vec<HookEvent>>>,
    _handle: ListenerHandle,
}

/// How a stand-in was started: what the CLI would know about itself.
struct Launch {
    argv: Vec<String>,
    run: String,
}

/// `molf-shim.exe` beside the server, built once per test binary into the
/// same target directory and profile.
fn shim_beside_server() {
    static BUILT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    BUILT.get_or_init(|| {
        let shim = Path::new(SERVER).with_file_name("molf-shim.exe");
        let profile = Path::new(SERVER).parent().expect("target/<profile>");
        let target = profile.parent().expect("a target directory");
        let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        cargo.current_dir(env!("CARGO_MANIFEST_DIR")).args(["build", "-p", "molf-shim", "--target-dir"]).arg(target);
        if profile.file_name().is_some_and(|name| name == "release") {
            cargo.arg("--release");
        }
        let built = cargo.status().expect("cargo runs");
        assert!(built.success() && shim.is_file(), "{} was not built: {built}", shim.display());
    });
}

fn bench() -> Bench {
    shim_beside_server();
    let root = tempfile::tempdir().unwrap();
    // A space and a quote in the folders, as a person's profile may have —
    // except the runtime directory, which Codex's adapter needs plain.
    let base = root.path().join("it's a home");
    let (shims, runtime, real) = (base.join("molf shims"), root.path().join("runtime"), base.join("real bin"));
    std::fs::create_dir_all(&real).unwrap();
    for (name, version) in [("claude", "2.1.278 (Claude Code)"), ("codex", "codex-cli 0.155.0-alpha.9.2")] {
        // `echo(` prints an empty tail as an empty line, not "ECHO is off.".
        let script = format!(
            "@echo off\r\n\
             if \"%~1\"==\"--version\" (echo {version}& exit /b 0)\r\n\
             >\"%REPORT%\\tail\" echo(%*\r\n\
             >\"%REPORT%\\run\" echo(%MOLF_AGENT_RUN%\r\n"
        );
        std::fs::write(real.join(format!("{name}.cmd")), script).unwrap();
    }
    let (sender, reports) = std::sync::mpsc::channel();
    molf_agents::install_with_path(&shims, &runtime, Path::new(SERVER), real.clone().into(), move |reports| {
        sender.send(reports).unwrap()
    })
    .unwrap();
    let reports = reports.recv().unwrap();
    assert!(
        reports.iter().all(|report| matches!(report.outcome, molf_agents::Outcome::Attached { version: Some(_) })),
        "the shim must find the .cmd and read its version: {reports:?}"
    );

    let events = Arc::new(Mutex::new(Vec::new()));
    let socket = root.path().join("hooks.sock");
    let handle = molf_agents::listen(&socket, {
        let events = events.clone();
        move |event| events.lock().unwrap().push(event)
    })
    .unwrap();
    let windows = system_root();
    let path = std::env::join_paths([shims, real, windows.join("System32"), windows]).unwrap();
    Bench { root, path, socket, events, _handle: handle }
}

fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
}

/// What every Windows process expects to find, whatever else is cleared:
/// Winsock and `cmd.exe` both read these.
fn base_env() -> Vec<(&'static str, OsString)> {
    let windows = system_root();
    vec![("SystemRoot", windows.clone().into()), ("ComSpec", windows.join(r"System32\cmd.exe").into())]
}

impl Bench {
    /// `name` typed at a `cmd.exe` prompt in a session: the shim's `.exe` is
    /// first on `PATH`, the real `.cmd` after it.
    fn launch(&self, name: &str, args: &[&str]) -> Launch {
        let output = self.command(name, args).envs(self.session_env()).output().unwrap();
        assert_silent_success(&output);
        Launch { argv: split(&self.read("tail")), run: self.read("run") }
    }

    fn command(&self, name: &str, args: &[&str]) -> Command {
        let mut command = Command::new(system_root().join(r"System32\cmd.exe"));
        command
            .args(["/d", "/c", name])
            .args(args)
            .env_clear()
            .envs(base_env())
            .env("PATH", &self.path)
            .env("PATHEXT", ".COM;.EXE;.BAT;.CMD")
            .env("REPORT", self.root.path());
        command
    }

    fn read(&self, name: &str) -> String {
        let text = std::fs::read_to_string(self.root.path().join(name)).unwrap();
        text.strip_suffix("\r\n").unwrap_or(&text).to_string()
    }

    /// What the daemon puts into a pseudoconsole.
    fn session_env(&self) -> Vec<(&'static str, OsString)> {
        address(&self.socket, "")[..3].to_vec()
    }

    /// The environment a hook inherits from the agent that runs it.
    fn agent_env(&self, launch: &Launch) -> Vec<(&'static str, OsString)> {
        address(&self.socket, &launch.run)
    }

    /// Claude Code: the `--settings` file, hooks in exec form, no shell.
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
    /// handed to `%COMSPEC% /C` wrapped in one more pair of quotes, verbatim,
    /// as Codex's command runner does.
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
                    let mut command = Command::new(system_root().join(r"System32\cmd.exe"));
                    command.arg("/C").raw_arg(format!("\"{}\"", hook["command"].as_str().unwrap()));
                    run_hook(command, self.agent_env(launch), payload, hook["timeout"].as_integer().unwrap() as u64);
                }
            }
        }
    }

    /// Everything delivered so far: once a hook fired after all the others
    /// has arrived, every event before it has.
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

/// An argument tail split as the Universal C Runtime splits it — what
/// `node.exe` behind npm's script receives. Not `CommandLineToArgvW`: the
/// two disagree on `""` inside quotes, which is exactly how a quote reaches
/// a program through `cmd.exe`.
fn split(tail: &str) -> Vec<String> {
    let chars: Vec<char> = tail.chars().collect();
    let (mut words, mut at) = (Vec::new(), 0);
    loop {
        while chars.get(at).is_some_and(|c| *c == ' ' || *c == '\t') {
            at += 1;
        }
        if at == chars.len() {
            return words;
        }
        let (mut word, mut quoted) = (String::new(), false);
        loop {
            let mut slashes = 0;
            while chars.get(at) == Some(&'\\') {
                slashes += 1;
                at += 1;
            }
            let mut copy = true;
            if chars.get(at) == Some(&'"') {
                if slashes % 2 == 0 {
                    if quoted && chars.get(at + 1) == Some(&'"') {
                        at += 1;
                    } else {
                        copy = false;
                        quoted = !quoted;
                    }
                }
                slashes /= 2;
            }
            word.extend(std::iter::repeat_n('\\', slashes));
            match chars.get(at) {
                None => break,
                Some(' ' | '\t') if !quoted => break,
                Some(c) => {
                    if copy {
                        word.push(*c);
                    }
                    at += 1;
                }
            }
        }
        words.push(word);
    }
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
    // A hook with nothing to send may be gone before its input is written.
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
fn the_runtime_split_is_the_one_node_sees() {
    assert_eq!(split(r#"a "b c" d"#), ["a", "b c", "d"]);
    assert_eq!(split(r#""say ""hi""" x"#), [r#"say "hi""#, "x"]);
    assert_eq!(split(r#"C:\a\ "C:\b c\\" \"q"#), [r"C:\a\", r"C:\b c\", r#""q"#]);
    assert_eq!(split(r#""" x"#), ["", "x"]);
    assert!(split("  ").is_empty());
}

#[test]
fn a_claude_code_turn_arrives_as_signals_in_order() {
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
    let expected = [
        Signal::Started,
        Signal::Prompt { text: prompt.into() },
        Signal::Working,
        Signal::Working,
        Signal::Waiting { what: "Bash".into() },
        Signal::Done,
        Signal::Ended,
    ];
    let expected: Vec<HookEvent> =
        expected.into_iter().map(|signal| addressed(Agent::Claude, &launch.run, signal)).collect();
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

/// The run id is the shim's pid and the time: the shim lives exactly as long
/// as the agent it waits for (D270).
#[test]
fn a_late_hook_of_an_old_run_still_says_which_run_it_was() {
    let bench = bench();
    let old = bench.launch("claude", &[]);
    let new = bench.launch("claude", &[]);
    assert_ne!(old.run, new.run);

    bench.claude_fires(&new, "SessionStart", &serde_json::json!({ "source": "startup" }));
    bench.claude_fires(&old, "Stop", &Value::Null);

    assert_eq!(
        bench.signals(),
        [addressed(Agent::Claude, &new.run, Signal::Started), addressed(Agent::Claude, &old.run, Signal::Done)]
    );
    assert_eq!(molf_agents::run_pid(&old.run).map(|pid| pid > 4), Some(true));
}

/// Outside molf the shim adds nothing and hands the CLI's exit code back
/// whole — a crash's code does not fit in a byte.
#[test]
fn outside_molf_the_cli_runs_bare_and_its_code_comes_back() {
    let bench = bench();
    assert_silent_success(&bench.command("claude", &["--x", "two words"]).output().unwrap());
    assert_eq!(split(&bench.read("tail")), ["--x", "two words"]);
    assert_eq!(bench.read("run"), "", "no run outside a session");

    let real = bench.root.path().join("it's a home").join("real bin").join("claude.cmd");
    std::fs::write(&real, "@exit /b -1073741819\r\n").unwrap();
    let crashed = bench.command("claude", &[]).envs(bench.session_env()).output().unwrap();
    assert_eq!(crashed.status.code(), Some(-1073741819), "{crashed:?}");
}

#[test]
fn outside_molf_the_hook_is_silent() {
    let mut command = Command::new(hook());
    command.args(["claude", "UserPromptSubmit"]);
    run_hook(command, Vec::new(), &serde_json::json!({ "prompt": "secret" }), 5);
}

#[test]
fn a_dead_socket_costs_a_moment_and_no_noise() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = Command::new(hook());
    command.args(["claude", "Stop", "-"]);
    run_hook(command, address(&dir.path().join("never.sock"), "1-1"), &Value::Null, 1);
}
