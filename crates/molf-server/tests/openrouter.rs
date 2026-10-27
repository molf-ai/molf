//! Claude Code on OpenRouter (D459) through a daemon of the test's own: a
//! terminal whose environment the daemon makes from the key it keeps, the
//! line typed at its shell without the key, the folder that is no account,
//! and the same session after a restart — on OpenRouter while the key is
//! kept, a plain shell once it is gone. The key is a fake one put where a
//! connected key is kept; no request is made with it, and the `claude`
//! that runs is a stand-in that writes down what it was started with.

#![cfg(unix)]

mod common;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

use common::{claude::*, *};
use molf_agents::{HookEvent, Signal};
use molf_proto::*;

const KEY: &str = "sk-or-v1-fake-key-for-tests";
const PRO: &str = "~deepseek/deepseek-pro-latest";
const FLASH: &str = "~deepseek/deepseek-flash-latest";
/// Where the kept key says OpenRouter is: nobody listens, nothing asks.
const BASE: &str = "http://127.0.0.1:9/api";

/// The variables a launch writes down, by name.
const VARIABLES: &[&str] = &[
    "MOLF_CLAUDE_ACCOUNT",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_FABLE_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "CLAUDE_CODE_SUBAGENT_MODEL",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
];

/// The stand-in `claude`: one file per launch in `reports`, its account,
/// the variables above — `unset` for one that is not — and its arguments.
fn stand_in_with_env(bin: &Path, reports: &Path) {
    std::fs::create_dir_all(bin).unwrap();
    std::fs::create_dir_all(reports).unwrap();
    let names = VARIABLES.join(" ");
    let script = "#!/bin/sh\n\
         if [ \"$1\" = --version ]; then echo '2.1.278 (Claude Code)'; exit 0; fi\n\
         {\n\
           echo \"config=${CLAUDE_CONFIG_DIR-unset}\"\n\
           for v in NAMES; do eval \"printf 'env %s=%s\\n' $v \\\"\\${$v-unset}\\\"\"; done\n\
           for a do echo \"[$a]\"; done\n\
         } > 'REPORTS'/.run-$$\n\
         mv 'REPORTS'/.run-$$ 'REPORTS'/run-$$\n\
         trap 'kill $! 2>/dev/null; exit 0' TERM\n\
         sleep 600 & wait $!\n"
        .replace("NAMES", &names)
        .replace("REPORTS", &reports.display().to_string());
    let path = bin.join("claude");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// What a launch wrote of `name`.
fn variable<'a>(report: &'a [String], name: &str) -> Option<&'a str> {
    report.iter().find_map(|line| line.strip_prefix(&format!("env {name}=")))
}

/// A launch's arguments, unbracketed.
fn arguments(report: &[String]) -> Vec<&str> {
    report.iter().filter_map(|line| line.strip_prefix('[')?.strip_suffix(']')).collect()
}

struct Stage {
    daemon: Daemon,
    peer: Peer,
    home: PathBuf,
    project: PathBuf,
    reports: PathBuf,
}

/// A daemon at a home with the person's two accounts, whose terminals
/// start a shell with the shims and the stand-in first on its `PATH` —
/// and, when `connected`, OpenRouter's key kept as connecting keeps it.
fn stage(connected: bool) -> Stage {
    let temp = temp_dir("molf-o");
    let root = temp.path().to_path_buf();
    let (bin, reports) = (root.join("bin"), root.join("reports"));
    stand_in_with_env(&bin, &reports);
    let dirs = molf_platform::Dirs::new(root.join("config"), root.join("state"), root.join("run"));
    let shims = dirs.shim_dir();
    let shell = shell_in_front(&bin, &shims);
    std::fs::create_dir_all(root.join("config")).unwrap();
    let json = format!(r#"{{ "terminal": {{ "shell": "{}" }} }}"#, shell.display());
    std::fs::write(root.join("config/daemon.json"), json).unwrap();
    if connected {
        keep_key(&root.join("state"));
    }
    let (daemon, home) = start_at_home_in(temp);
    assert_eq!(daemon.dirs.shim_dir(), shims, "the shell puts the daemon's shims first");
    shims_for(&daemon, &bin);
    let project = folder(&root, "project");
    let peer = connect(&daemon);
    Stage { daemon, peer, home, project, reports }
}

/// OpenRouter's key where a connected one is kept (D401).
fn keep_key(state: &Path) {
    let integrations = state.join("integrations");
    std::fs::create_dir_all(&integrations).unwrap();
    let stored = serde_json::json!({ "token": KEY, "base_url": BASE, "verified": true });
    let file = integrations.join("openrouter.json");
    std::fs::write(&file, stored.to_string()).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
}

fn spawn_call(cwd: &Path, model: &str, small: &str, flags: &[&str]) -> Call {
    Call::SpawnOpenRouter {
        cwd: WirePath::new(cwd),
        model: model.into(),
        small_model: small.into(),
        flags: flags.iter().map(|f| f.to_string()).collect(),
        cols: 100,
        rows: 30,
        name: None,
    }
}

fn kept_file(daemon: &Daemon) -> String {
    std::fs::read_to_string(daemon.dirs.state.join("sessions.json")).unwrap_or_default()
}

fn openrouter_dir(daemon: &Daemon) -> PathBuf {
    daemon.dirs.state.join("openrouter").join("claude")
}

impl Stage {
    fn spawn(&self) -> SessionInfo {
        match self.peer.call(spawn_call(&self.project, PRO, FLASH, &["--dangerously-skip-permissions"])) {
            CallResult::Spawned { session } => session,
            other => panic!("not started: {other:?}"),
        }
    }

    /// The launches so far once there are `count`.
    fn launched(&self, count: usize, session: &SessionInfo) -> Vec<(u32, Vec<String>)> {
        if !until(|| launches(&self.reports).len() == count) {
            let mut replica = self.peer.attach(session.id);
            self.peer.settle(session.id, &mut replica);
            panic!("{} launches, not {count}:\n{}", launches(&self.reports).len(), text_of(&replica));
        }
        launches(&self.reports)
    }

    fn hooks(&self, session: &SessionInfo, pid: u32, transcript: &Path) {
        for signal in [
            Signal::Started,
            Signal::Conversation { id: ID.into(), transcript: transcript.to_path_buf() },
            Signal::Done,
        ] {
            self.daemon.hub.agent_event(HookEvent {
                session: session.id.0,
                incarnation: session.incarnation,
                agent: molf_agents::Agent::Claude,
                run: format!("{pid}-1"),
                signal,
            });
        }
    }
}

/// D459: the terminal's shell has OpenRouter in its environment — the
/// address, the key, `ANTHROPIC_API_KEY` set empty, the model in every
/// tier and the small one in its own — and `claude` with the person's flags
/// and the model typed at it; the key is in no line on the screen and not
/// in `sessions.json`. Its folder is the daemon's, seeded once, no account
/// of the person's, and a choice of account leaves the run where it is.
#[test]
fn claude_starts_on_openrouter_with_the_key_in_its_environment_only() {
    let stage = stage(true);
    let session = stage.spawn();
    assert_eq!(session.cwd.as_path(), stage.project);
    let (pid, report) = stage.launched(1, &session).remove(0);
    let dir = openrouter_dir(&stage.daemon);
    assert_eq!(report[0], format!("config={}", dir.display()), "the shim keeps OpenRouter's folder");
    assert_eq!(variable(&report, "MOLF_CLAUDE_ACCOUNT"), Some(dir.to_str().unwrap()));
    assert_eq!(variable(&report, "ANTHROPIC_BASE_URL"), Some(BASE));
    assert_eq!(variable(&report, "ANTHROPIC_AUTH_TOKEN"), Some(KEY));
    assert_eq!(variable(&report, "ANTHROPIC_API_KEY"), Some(""), "set, and empty");
    for tier in [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_FABLE_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "CLAUDE_CODE_SUBAGENT_MODEL",
    ] {
        assert_eq!(variable(&report, tier), Some(PRO), "{tier}");
    }
    assert_eq!(variable(&report, "ANTHROPIC_DEFAULT_HAIKU_MODEL"), Some(FLASH));
    assert_eq!(variable(&report, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"), Some("1"));
    let words = arguments(&report);
    assert!(words.contains(&"--settings"), "behind the shim, its hooks given: {words:?}");
    let theirs = &words[words.len() - 3..];
    assert_eq!(theirs, ["--dangerously-skip-permissions", "--model", PRO], "{words:?}");
    assert!(!words.iter().any(|w| w.contains(KEY)), "the key is no argument");

    let mut replica = stage.peer.attach(session.id);
    stage.peer.settle(session.id, &mut replica);
    let screen = text_of(&replica);
    assert!(
        screen.contains("claude --dangerously-skip-permissions --model '~deepseek/deepseek-pro-latest'"),
        "{screen}"
    );
    assert!(!screen.contains(KEY), "{screen}");
    assert!(until(|| kept_file(&stage.daemon).contains("openrouter")), "{}", kept_file(&stage.daemon));
    let kept = kept_file(&stage.daemon);
    assert!(!kept.contains(KEY), "{kept}");
    let kept: serde_json::Value = serde_json::from_str(&kept).unwrap();
    assert_eq!(
        kept["sessions"][0]["profile"],
        serde_json::json!({ "kind": "openrouter", "model": PRO, "small_model": FLASH })
    );

    // The folder: the daemon's, private, seeded for a first run once.
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    let seeded = dir.join(".claude.json");
    assert_eq!(std::fs::read_to_string(&seeded).unwrap().trim(), r#"{"hasCompletedOnboarding":true}"#);
    std::fs::write(&seeded, r#"{"hasCompletedOnboarding":true,"theme":"dark"}"#).unwrap();
    let again = stage.spawn();
    stage.launched(2, &again);
    assert!(std::fs::read_to_string(&seeded).unwrap().contains("theme"), "Claude Code's own file is left alone");
    assert!(!mcp_file_exists(&stage.daemon), "OpenRouter alone gives agents no MCP server");

    // Its conversation is in OpenRouter's folder: no account of the
    // person's, which a choice of one does not move.
    let transcript = dir.join("projects/-project").join(format!("{ID}.jsonl"));
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "{}\n").unwrap();
    stage.hooks(&session, pid, &transcript);
    let secondary = stage.home.join(".claude-secondary");
    stage.peer.ok(Call::SetAccount { dir: WirePath::new(&secondary), provider: Provider::Claude });
    stage.peer.ok(Call::SetProjectAccount {
        provider: Provider::Claude,
        folder: stage.project.clone().into(),
        account: Some(stage.home.join(".claude").into()),
    });
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(launches(&stage.reports).len(), 2, "not started again on an account");
    assert!(molf_platform::process::alive(pid));
    let CallResult::State(state) = stage.peer.call(Call::Subscribe) else { panic!() };
    let accounts = state.accounts_of(Provider::Claude).cloned().unwrap();
    assert!(accounts.moves.is_empty(), "{:?}", accounts.moves);
    assert!(!accounts.list.iter().any(|a| a.dir.as_path() == dir), "OpenRouter's folder is no account");
}

fn mcp_file_exists(daemon: &Daemon) -> bool {
    molf_agents::mcp::mcp_file(&daemon.dirs.runtime).exists()
}

/// D459: what is not a model's id or a plain word is refused before
/// anything is started, and so is a host without the key.
#[test]
fn a_bad_model_or_flag_and_a_host_without_the_key_start_nothing() {
    let keyed = stage(true);
    for call in [
        spawn_call(&keyed.project, "x; rm -rf ~", FLASH, &[]),
        spawn_call(&keyed.project, PRO, "$(id)", &[]),
        spawn_call(&keyed.project, PRO, FLASH, &["--a b"]),
        spawn_call(&keyed.project, PRO, FLASH, &["--x;id"]),
        spawn_call(&keyed.project, PRO, FLASH, &["--add-dir", "~/notes"]),
        // The model is the call's own: a second one in the flags would be
        // the one a restart reads.
        spawn_call(&keyed.project, PRO, FLASH, &["--model", "opus"]),
        spawn_call(&keyed.project, PRO, FLASH, &["--model=opus"]),
    ] {
        let error = keyed.peer.error(call.clone());
        assert_eq!(error.code, ErrorCode::Unsupported, "{call:?}");
    }
    let CallResult::Sessions { sessions } = keyed.peer.call(Call::ListSessions) else { panic!() };
    assert!(sessions.is_empty(), "{sessions:?}");

    let bare = stage(false);
    let error = bare.peer.error(spawn_call(&bare.project, PRO, FLASH, &[]));
    assert_eq!(error.integration_failure(), Some(&IntegrationFailure::NotConnected));
    assert!(!openrouter_dir(&bare.daemon).exists(), "nothing made for a key that is not there");
}

/// D444, D459: "Stop and delete" on Claude Code on OpenRouter stops the
/// session and takes its conversation from OpenRouter's folder — which no
/// list shows, and which is still where it was — into the trash; the Undo
/// puts it back.
#[test]
fn stop_and_delete_takes_its_conversation_from_openrouters_folder() {
    let stage = stage(true);
    let session = stage.spawn();
    let (pid, _) = stage.launched(1, &session).remove(0);
    let dir = openrouter_dir(&stage.daemon);
    let transcript = dir.join("projects/-project").join(format!("{ID}.jsonl"));
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "{}\n").unwrap();
    stage.hooks(&session, pid, &transcript);

    let call = WhichConversation::Session { session: session.id, incarnation: session.incarnation };
    let result = stage.peer.call(Call::DeleteConversation { conversation: call });
    let CallResult::ConversationDeleted(deleted) = result else { panic!("{result:?}") };
    assert_eq!(deleted.id, ID);
    assert!(!stage.daemon.hub.has_session(session.id), "stopped");
    assert!(!transcript.exists(), "and its conversation in the trash");
    stage.peer.ok(Call::RestoreConversation { trashed: deleted.trashed });
    assert!(transcript.is_file(), "back with the Undo");
}

/// Stops the daemon as an update does, and starts the next one on the same
/// directories.
fn restart(daemon: Daemon, peer: Peer) -> Daemon {
    peer.ok(Call::Shutdown);
    assert!(until(|| daemon.hub.has_left()), "the daemon left");
    drop(peer);
    start_at_home_in(daemon.into_temp()).0
}

/// D296, D459: a restart brings Claude Code back on OpenRouter — its
/// environment made again from the key kept now, its conversation resumed
/// with its model — and with the key gone the session comes back a plain
/// shell, never Claude Code on the person's own account.
#[test]
fn a_restart_brings_it_back_on_openrouter_and_a_shell_once_the_key_is_gone() {
    let stage = stage(true);
    let session = stage.spawn();
    let (pid, _) = stage.launched(1, &session).remove(0);
    let dir = openrouter_dir(&stage.daemon);
    let transcript = dir.join("projects/-project").join(format!("{ID}.jsonl"));
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "{}\n").unwrap();
    stage.hooks(&session, pid, &transcript);
    assert!(until(|| kept_file(&stage.daemon).contains(ID)), "{}", kept_file(&stage.daemon));
    assert!(!kept_file(&stage.daemon).contains(KEY));

    let Stage { daemon, peer, reports, .. } = stage;
    let daemon = restart(daemon, peer);
    let peer = connect(&daemon);
    if !until(|| launches(&reports).len() == 2) {
        let mut replica = peer.attach(session.id);
        peer.settle(session.id, &mut replica);
        panic!("Claude Code never came back:\n{}", text_of(&replica));
    }
    let (_, report) = launches(&reports).into_iter().find(|(p, _)| *p != pid).unwrap();
    assert_eq!(report[0], format!("config={}", dir.display()));
    assert_eq!(variable(&report, "ANTHROPIC_AUTH_TOKEN"), Some(KEY), "made again from the store");
    assert_eq!(variable(&report, "ANTHROPIC_DEFAULT_SONNET_MODEL"), Some(PRO));
    assert_eq!(variable(&report, "ANTHROPIC_DEFAULT_HAIKU_MODEL"), Some(FLASH), "the small model from the mark");
    assert_eq!(variable(&report, "ANTHROPIC_API_KEY"), Some(""));
    let words = arguments(&report);
    let resumed = words.iter().position(|w| *w == "--resume").expect("resumed");
    assert_eq!(words[resumed..], ["--resume", ID, "--dangerously-skip-permissions", "--model", PRO], "{words:?}");
    assert!(until(|| kept_file(&daemon).contains("openrouter")), "the mark is kept again");
    assert!(!kept_file(&daemon).contains(KEY));

    // Disconnected meanwhile: back as a shell, and nothing of OpenRouter's.
    std::fs::remove_file(daemon.dirs.state.join("integrations/openrouter.json")).unwrap();
    let daemon = restart(daemon, peer);
    let peer = connect(&daemon);
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
    assert_eq!(sessions.iter().map(|s| s.id).collect::<Vec<_>>(), [session.id]);
    let back = &sessions[0];
    let mut replica = peer.attach(back.id);
    peer.type_line(back, "echo \"key=${ANTHROPIC_AUTH_TOKEN-none} at=${MOLF_CLAUDE_ACCOUNT-none}\"");
    assert!(peer.wait_for_text(back.id, &mut replica, "key=none at=none"), "{}", text_of(&replica));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(launches(&reports).len(), 2, "no Claude Code without the key");
    assert!(until(|| !kept_file(&daemon).contains("openrouter")), "{}", kept_file(&daemon));
}
