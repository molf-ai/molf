//! `molf-server ctl` against a daemon of its own, the way a script runs it:
//! this package's binary, a daemon it starts in a temporary home, a session
//! with an agent in it — a shell script playing Claude Code through the
//! hook, so no real agent runs — and every command's JSON read back.

// The fake agent is a POSIX script, and the daemon's environment the login
// shell's (D208).
#![cfg(unix)]

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde_json::Value;

const SERVER: &str = env!("CARGO_BIN_EXE_molf-server");

struct Home {
    temp: tempfile::TempDir,
    flags: Vec<String>,
}

/// Under `/tmp` whatever `TMPDIR` says: a socket path is capped near 108
/// bytes. The profile gives the daemon a `PATH` with no agent of the
/// person's on it: whatever `claude` this machine has must not run.
fn home() -> Home {
    let temp = tempfile::Builder::new().prefix("molf-c").tempdir_in("/tmp").unwrap();
    std::fs::write(temp.path().join(".profile"), "export PATH=/usr/bin:/bin\n").unwrap();
    let flags = ["c", "s", "r"]
        .iter()
        .zip(["--config-dir", "--state-dir", "--runtime-dir"])
        .flat_map(|(dir, flag)| [flag.to_string(), temp.path().join(dir).display().to_string()])
        .collect();
    Home { temp, flags }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = Command::new(SERVER).arg("stop").args(&self.flags).stdout(Stdio::null()).status();
    }
}

impl Home {
    fn path(&self) -> PathBuf {
        std::fs::canonicalize(self.temp.path()).unwrap()
    }

    /// `ctl <args> --json`, as a script runs it: its JSON and exit code.
    /// The daemon it may start is started with this environment.
    fn ctl(&self, args: &[&str]) -> (Value, i32) {
        self.ctl_with_input(args, None)
    }

    fn ctl_with_input(&self, args: &[&str], input: Option<&str>) -> (Value, i32) {
        let mut command = Command::new(SERVER);
        command
            .arg("ctl")
            .args(args)
            .arg("--json")
            .args(&self.flags)
            .env("HOME", self.temp.path())
            .env("SHELL", "/bin/sh")
            .env_remove("CLAUDE_CONFIG_DIR")
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        if let Some(input) = input {
            use std::io::Write as _;
            child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        }
        let output = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let value = serde_json::from_str(stdout.trim()).unwrap_or_else(|error| {
            panic!("ctl {args:?}: not JSON ({error}): {stdout} / {}", String::from_utf8_lossy(&output.stderr))
        });
        (value, output.status.code().unwrap_or(-1))
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (value, code) = self.ctl(args);
        assert_eq!(code, 0, "ctl {args:?}: {value}");
        value
    }

    fn session(&self, id: &str) -> Value {
        let sessions = self.ok(&["sessions"]);
        sessions["sessions"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or(Value::Null)
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Claude Code as far as `ctl` sees it: `SessionStart` through the hook
/// with its transcript, an input box between two rules, and for each line
/// typed a turn — `UserPromptSubmit` and the prompt in the transcript, a
/// second of work, the answer on the screen, `Stop`, and only a second
/// later the answer in the transcript, as Claude Code was seen to write it
/// at 330 ms from its host (D313).
fn fake_agent(dir: &Path) -> PathBuf {
    let script = dir.join("fake-claude");
    let text = r#"#!/bin/sh
hook() { "SERVER" hook claude "$@"; }
export MOLF_AGENT_RUN="$$-fake"
dir="$HOME/.claude/projects/$(pwd -P | sed 's/[^A-Za-z0-9]/-/g')"
mkdir -p "$dir"
transcript="$dir/fake-conversation.jsonl"
printf '{"session_id":"fake-conversation","transcript_path":"%s","hook_event_name":"SessionStart","source":"startup"}' "$transcript" | hook SessionStart
n=0
while :; do
  printf '%s\n' '────────────────────────' '❯ ' '────────────────────────'
  IFS= read -r line || break
  n=$((n+1))
  printf '{"prompt":"%s","hook_event_name":"UserPromptSubmit"}' "$line" | hook UserPromptSubmit
  printf '{"type":"user","sessionId":"fake-conversation","message":{"role":"user","content":"%s"}}\n' "$line" >> "$transcript"
  sleep 1
  printf '● echo: %s\n' "$line"
  hook Stop - < /dev/null
  sleep 1
  printf '{"type":"assistant","isSidechain":false,"sessionId":"fake-conversation","timestamp":"t%s","message":{"id":"m%s","role":"assistant","content":[{"type":"text","text":"echo: %s"}]}}\n' "$n" "$n" "$line" >> "$transcript"
done
"#
    .replace("SERVER", SERVER);
    std::fs::write(&script, text).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[test]
fn a_script_drives_an_agent_session_end_to_end() {
    let home = home();
    let work = home.path().join("work dir");
    std::fs::create_dir_all(&work).unwrap();
    let agent = fake_agent(&home.path());

    // Looking does not start a daemon; only making a session does.
    let (none, code) = home.ctl(&["sessions"]);
    assert_eq!((code, none["error"]["code"].as_str()), (2, Some("no_daemon")), "{none}");

    // Eight rows, so that one turn already pushes the start into history.
    let made = home.ok(&[
        "new",
        "--cwd",
        work.to_str().unwrap(),
        "--name",
        "fake",
        "--command",
        agent.to_str().unwrap(),
        "--cols",
        "60",
        "--rows",
        "8",
    ]);
    let id = made["id"].as_str().unwrap().to_string();
    assert_eq!(made["cwd"], work.to_str().unwrap());
    until("the agent says it started", || home.session(&id)["agent"]["state"] == "present");
    let listed = home.session(&id);
    assert_eq!(listed["agent"]["kind"], "claude");
    assert_eq!(listed["agent"]["idle"], true);
    assert_eq!(listed["name"], "fake");
    assert_eq!(listed["running"], true);
    assert_eq!(listed["git"], Value::Null);
    if cfg!(target_os = "linux") {
        assert!(listed["started_at"].as_u64().is_some() && listed["last_output_at"].as_u64().is_some(), "{listed}");
    }

    // The input box, and the cursor in it.
    let (shown, code) = home.ctl(&["wait", &id[..6], "--until", "idle", "--timeout", "10"]);
    assert_eq!((code, &shown["satisfied"], &shown["by"]), (0, &Value::Bool(true), &Value::from("agent")), "{shown}");
    until("the input box is drawn", || {
        let screen = home.ok(&["screen", &id]);
        screen["lines"].as_array().unwrap().iter().any(|line| line == "❯")
    });
    let screen = home.ok(&["screen", &id]);
    let lines = screen["lines"].as_array().unwrap();
    let row = screen["cursor"]["row"].as_u64().unwrap() as usize;
    assert_eq!(row, lines.len() - 1, "the cursor's row is kept though blank: {screen}");
    assert_eq!(lines[row - 2], "❯", "under the box, where `read` waits: {screen}");

    // A task in, the turn worked through, the answer out.
    let (sent, code) = home.ctl_with_input(&["send", &id, "--text", "-"], Some("hello world\n"));
    assert_eq!(code, 0, "{sent}");
    assert_eq!(sent["pasted"], 11, "the line break standard input ends with is not pasted");
    let (working, code) = home.ctl(&["wait", &id, "--until", "working", "--timeout", "5"]);
    assert_eq!(code, 0, "{working}");
    assert_eq!(working["state"], "working");
    let (idle, code) = home.ctl(&["wait", &id, "--until", "idle", "--timeout", "10"]);
    assert_eq!(code, 0, "{idle}");
    assert_eq!(idle["state"], "done");
    let said = home.ok(&["last-message", &id]);
    assert_eq!(said["text"], "echo: hello world");
    assert_eq!(said["conversation"], "fake-conversation");
    let lines = |screen: &Value| -> Vec<String> {
        screen["lines"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect()
    };
    let tail = home.ok(&["screen", &id, "--lines", "5"]);
    assert_eq!(lines(&tail)[0], "● echo: hello world", "{tail}");
    assert_eq!(lines(&tail).len(), 5);
    // The command typed at the shell's prompt has left the eight rows; the
    // history above them comes too when more lines are asked for.
    let whole = home.ok(&["screen", &id, "--lines", "30"]);
    assert_eq!(whole["rows"], 8);
    let whole = lines(&whole);
    assert!(whole.len() > 8 && whole[0].ends_with("fake-claude"), "{whole:?}");
    assert!(!lines(&home.ok(&["screen", &id])).iter().any(|line| line.ends_with("fake-claude")));
    assert_eq!(home.session(&id)["name"], "fake", "the person's name outranks the prompt's");

    // A wait that is not met in time says so, and is not an error.
    let (late, code) = home.ctl(&["wait", &id, "--until", "working", "--timeout", "0.5"]);
    assert_eq!((code, &late["satisfied"]), (1, &Value::Bool(false)), "{late}");

    // Enter alone, and text without Enter — typed as keys this time — are
    // separate.
    let (typed, code) = home.ctl(&["send", &id, "--text", "half", "--type", "--no-enter"]);
    assert_eq!((code, &typed["typed"]), (0, &Value::Bool(true)), "{typed}");
    let (_, code) = home.ctl(&["send", &id]);
    assert_eq!(code, 0);
    let (idle, code) = home.ctl(&["wait", &id, "--until", "working", "--timeout", "5"]);
    assert_eq!(code, 0, "{idle}");
    home.ok(&["wait", &id, "--timeout", "10"]);
    // Idle, and the answer not in the file for a second yet: not waited
    // for, it is not there — and the answer before is not passed off as it.
    let (early, code) = home.ctl(&["last-message", &id, "--wait", "0"]);
    assert_eq!((code, early["error"]["code"].as_str()), (1, Some("no_answer")), "{early}");
    assert_eq!(home.ok(&["last-message", &id])["text"], "echo: half");

    // A session nobody has.
    let (missing, code) = home.ctl(&["screen", "fffffffffffff"]);
    assert_eq!((code, missing["error"]["code"].as_str()), (3, Some("no_session")), "{missing}");

    // A plain shell beside it keeps the daemon from leaving once the
    // agent's session is gone (DM3).
    let shell = home.ok(&["new", "--cwd", work.to_str().unwrap()]);
    assert_eq!(home.session(shell["id"].as_str().unwrap())["agent"], Value::Null);
    home.ok(&["kill", &id]);
    until("the session is gone", || home.session(&id).is_null());
    let (gone, code) = home.ctl(&["send", &id, "--text", "x"]);
    assert_eq!(code, 3, "{gone}");
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"])
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn a_worktree_lies_beside_its_repository_with_a_session_in_it() {
    let home = home();
    let repo = home.path().join("shop");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("README"), "shop\n").unwrap();
    git(&repo, &["add", "README"]);
    git(&repo, &["commit", "-q", "-m", "first"]);

    let made = home.ok(&["worktree", "new", "--repo", repo.to_str().unwrap(), "--branch", "feat/sound"]);
    let path = home.path().join("shop-feat-sound");
    assert_eq!(made["worktree"]["path"], path.to_str().unwrap(), "{made}");
    assert_eq!(made["worktree"]["new_branch"], true);
    assert_eq!(made["cwd"], path.to_str().unwrap());
    assert!(path.join("README").is_file());

    let id = made["id"].as_str().unwrap();
    let listed = home.session(id);
    assert_eq!(listed["git"]["branch"], "feat/sound", "{listed}");
    assert_eq!(listed["git"]["root"], path.to_str().unwrap());
    assert_eq!(listed["git"]["repo"], repo.to_str().unwrap());

    // The same branch again: its folder is taken, nothing is overwritten.
    let (again, code) = home.ctl(&["worktree", "new", "--repo", repo.to_str().unwrap(), "--branch", "feat/sound"]);
    assert_eq!((code, again["error"]["code"].as_str()), (2, Some("worktree_exists")), "{again}");
    // From inside a worktree, the next one still lies beside the repository.
    let next = home.ok(&["worktree", "new", "--repo", path.to_str().unwrap(), "--branch", "fix"]);
    assert_eq!(next["worktree"]["path"], home.path().join("shop-fix").to_str().unwrap());
}

#[test]
fn send_queue_returns_an_id_and_lists_the_waiting_message() {
    let home = home();
    let session = home.ok(&["new", "--cwd", home.path().to_str().unwrap()]);
    let id = session["id"].as_str().unwrap();
    let queued = home.ok(&["send", id, "--queue", "--text", "next message"]);
    assert!(queued["queued"].as_u64().is_some());
    let shown = home.session(id);
    assert_eq!(shown["queued"][0]["id"], queued["queued"]);
    assert_eq!(shown["queued"][0]["preview"], "next message");
}

/// D388: a recording into text the way a script asks — a file or standard
/// input to `ctl transcribe`, the text in its JSON — by the daemon's own
/// recogniser: the real helper against the stub faster-whisper beside it.
#[test]
fn a_recording_becomes_text_for_a_script() {
    if !Command::new("python3").arg("--version").output().is_ok_and(|out| out.status.success()) {
        eprintln!("skipped: no python3");
        return;
    }
    let home = home();
    let stub = concat!(env!("CARGO_MANIFEST_DIR"), "/../molf-voice/whisper/stub");
    let config = serde_json::json!({ "voice": {
        "enabled": true,
        "provider": "whisper",
        "whisper": { "command": ["env", format!("PYTHONPATH={stub}"), "python3", "-S", "-B"], "language": "ru" },
    }});
    std::fs::create_dir_all(home.path().join("c")).unwrap();
    std::fs::write(home.path().join("c/daemon.json"), config.to_string()).unwrap();
    // A session keeps the daemon up between the commands (DM3).
    home.ok(&["new", "--cwd", home.path().to_str().unwrap()]);

    let note = home.path().join("note.wav");
    std::fs::write(&note, "SAY:Сделай коммит и запушь в main.").unwrap();
    let heard = home.ok(&["transcribe", "--prepare", note.to_str().unwrap()]);
    assert_eq!(heard["text"], "Сделай коммит и запушь в main.", "{heard}");
    assert_eq!(heard["ready"]["model"], "large-v3-turbo");
    assert_eq!(heard["ready"]["device"], "cpu");
    assert!(heard["seconds"].as_f64().is_some() && heard["ready"]["seconds"].as_f64().is_some(), "{heard}");

    let (piped, code) = home.ctl_with_input(&["transcribe", "-"], Some("SAY:from a pipe"));
    assert_eq!((code, &piped["text"]), (0, &Value::from("from a pipe")), "{piped}");

    let (missing, code) = home.ctl(&["transcribe", "/nonexistent/note.ogg"]);
    assert_eq!((code, missing["error"]["code"].as_str()), (2, Some("unreadable")), "{missing}");

    // The daemon's reason, in words a person can act on.
    let gone = serde_json::json!({ "voice": {
        "enabled": true,
        "provider": "whisper",
        "whisper": { "command": "/nonexistent/python3" },
    }});
    std::fs::write(home.path().join("c/daemon.json"), gone.to_string()).unwrap();
    until("the daemon reads its file again", || home.ctl(&["transcribe", note.to_str().unwrap()]).1 == 2);
    let (failed, _) = home.ctl(&["transcribe", note.to_str().unwrap()]);
    assert_eq!(failed["error"]["code"], "voice", "{failed}");
    let message = failed["error"]["message"].as_str().unwrap();
    assert!(message.contains("/nonexistent/python3") && message.contains("voice.whisper.command"), "{message}");
}

/// D385: the time after which the model leaves memory comes from
/// daemon.json, and is counted on a thread outside `contain` (D343), where
/// a panic aborts the daemon with every terminal in it. A number of minutes
/// too large to add to a clock — typed by someone who wants the model kept
/// — is never, and the daemon and its session stay.
#[test]
fn minutes_too_many_to_count_do_not_end_the_daemon() {
    if !Command::new("python3").arg("--version").output().is_ok_and(|out| out.status.success()) {
        eprintln!("skipped: no python3");
        return;
    }
    let home = home();
    let stub = concat!(env!("CARGO_MANIFEST_DIR"), "/../molf-voice/whisper/stub");
    let config = serde_json::json!({ "voice": {
        "enabled": true,
        "provider": "whisper",
        "whisper": {
            "command": ["env", format!("PYTHONPATH={stub}"), "python3", "-S", "-B"],
            // Past what an `Instant` can be moved by, in a debug build and
            // without wrapping.
            "unload_after_minutes": 200_000_000_000_000_000_u64,
        },
    }});
    std::fs::create_dir_all(home.path().join("c")).unwrap();
    std::fs::write(home.path().join("c/daemon.json"), config.to_string()).unwrap();
    home.ok(&["new", "--cwd", home.path().to_str().unwrap()]);
    let note = home.path().join("note.wav");
    std::fs::write(&note, "SAY:one").unwrap();
    assert_eq!(home.ok(&["transcribe", "--prepare", note.to_str().unwrap()])["text"], "one");
    // The thread that ends an idle model has woken and counted by now.
    std::thread::sleep(std::time::Duration::from_millis(500));
    let sessions = home.ok(&["sessions"]);
    assert_eq!(sessions["sessions"].as_array().map(Vec::len), Some(1), "the daemon and its session: {sessions}");
    std::fs::write(&note, "SAY:two").unwrap();
    assert_eq!(home.ok(&["transcribe", note.to_str().unwrap()])["text"], "two");
}
