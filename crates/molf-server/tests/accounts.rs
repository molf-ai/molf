//! The agents' accounts of a host (D295, D370): found in a home of the
//! test's own, chosen by a call, a running Claude Code session moved to the
//! chosen one in its own terminal, and a new account logged in from a
//! terminal the daemon opens (D372) — against stand-in `claude` and `codex`
//! that only write down how they were started. No real Claude Code or Codex
//! runs, and no usage service is asked: these homes have no tokens.

#![cfg(unix)]

mod common;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use common::{claude::*, *};
use molf_agents::{HookEvent, Signal};
use molf_proto::*;

fn accounts(peer: &Peer) -> Accounts {
    accounts_of(peer, Provider::Claude)
}

fn accounts_of(peer: &Peer, provider: Provider) -> Accounts {
    match peer.call(Call::Subscribe) {
        CallResult::State(state) => state.accounts_of(provider).cloned().expect("a window is told the accounts"),
        other => panic!("{other:?}"),
    }
}

/// The accounts as the subscription last said, once `pick` likes them.
fn accounts_until(peer: &Peer, pick: impl FnMut(&Accounts) -> bool) -> Accounts {
    accounts_of_until(peer, Provider::Claude, pick)
}

fn accounts_of_until(peer: &Peer, provider: Provider, mut pick: impl FnMut(&Accounts) -> bool) -> Accounts {
    let mut last = None;
    let found = until(|| {
        let now = accounts_of(peer, provider);
        let good = pick(&now);
        last = Some(now);
        good
    });
    assert!(found, "never so: {last:?}");
    last.unwrap()
}

#[test]
fn the_homes_accounts_are_told_and_the_choice_is_kept_where_the_shim_reads_it() {
    let (daemon, home) = start_at_home();
    let peer = connect(&daemon);
    let state = accounts_until(&peer, |a| a.list.len() == 2);
    let dirs: Vec<PathBuf> = state.list.iter().map(|a| a.dir.0.clone()).collect();
    assert_eq!(dirs, [home.join(".claude"), home.join(".claude-secondary")]);
    assert_eq!(state.list[0].email.as_deref(), Some("main@example.com"));
    assert!(state.list[0].default && !state.list[1].default);
    assert_eq!(state.active.0, home.join(".claude"), "nothing chosen: the default");
    // No token in this home: the usage is not asked, and says why.
    assert!(state.list.iter().all(|a| a.usage.problem == Some(UsageProblem::NoCredentials)), "{state:?}");

    let secondary = home.join(".claude-secondary");
    peer.ok(Call::SetAccount { dir: WirePath::new(&secondary), provider: Provider::Claude });
    let changed = peer.wait_for(|u| match u {
        Update::StateChanged(StateChange { accounts: Some(accounts), .. }) => Some(accounts.active.clone()),
        _ => None,
    });
    assert_eq!(changed.map(|dir| dir.0), Some(secondary.clone()));
    let shim_reads =
        std::fs::read_to_string(molf_agents::account_file(&daemon.dirs.runtime, molf_agents::Agent::Claude)).unwrap();
    assert_eq!(shim_reads, format!("{}\n", secondary.display()));
    assert_eq!(std::fs::read_to_string(daemon.dirs.state.join("claude-account")).unwrap(), shim_reads);

    // Back to the default: the shim gets no directory at all.
    peer.ok(Call::SetAccount { dir: WirePath::new(home.join(".claude")), provider: Provider::Claude });
    assert_eq!(
        std::fs::read_to_string(molf_agents::account_file(&daemon.dirs.runtime, molf_agents::Agent::Claude)).unwrap(),
        ""
    );

    let error = peer
        .error(Call::SetAccount { dir: WirePath::new(home.join(".claude-secondary.bak")), provider: Provider::Claude });
    assert_eq!(error.code, ErrorCode::Missing);
    peer.ok(Call::RefreshUsage);
}

struct Stage {
    daemon: Daemon,
    peer: Peer,
    home: PathBuf,
    session: SessionInfo,
    reports: PathBuf,
    /// The first launch's pid and its run.
    pid: u32,
    run: String,
    transcript: PathBuf,
}

/// A shell in a project folder, and `claude --model opus "fix it"` typed at
/// it: the stand-in runs behind molf's shim, on the default account, and
/// its run says which conversation it is in, as `SessionStart` would.
fn stage() -> Stage {
    stage_with("plain")
}

fn stage_with(mode: &str) -> Stage {
    let temp = temp_dir("molf-a");
    let home = home(temp.path());
    let mut dirs =
        molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    dirs.home = Some(home.clone());
    let hub = molf_server::run_in_process_with(
        dirs.clone(),
        Box::new(molf_server::SystemAddresses),
        molf_server::Timing { move_startup: Duration::from_secs(4), ..Default::default() },
    )
    .unwrap();
    let daemon = Daemon { hub, dirs, _temp: temp };
    let peer = connect(&daemon);
    accounts_until(&peer, |a| a.list.len() == 2);
    let root = daemon._temp.path().to_path_buf();
    let (bin, reports) = (root.join("fake bin"), root.join("reports"));
    stand_in(&bin, &reports);
    std::fs::write(bin.join("claude"), include_str!("fixtures/account-startup.py")).unwrap();
    std::fs::write(reports.join("mode"), mode).unwrap();
    shims_for(&daemon, &bin);
    let project = folder(&root, "project");
    let shell = shell_in_front(&bin, &daemon.dirs.shim_dir());
    let session = peer.spawn_program(&project, Some(shell.to_str().unwrap()), &[]);
    let command = if mode == "plain" {
        "claude --model opus 'fix it'"
    } else {
        "claude --model opus --dangerously-skip-permissions 'fix it'"
    };
    peer.type_line(&session, command);
    if !until(|| launches(&reports).len() == 1) {
        let mut replica = peer.attach(session.id);
        peer.settle(session.id, &mut replica);
        panic!("the stand-in never started:\n{}", text_of(&replica));
    }
    let (pid, report) = launches(&reports).remove(0);
    assert_eq!(report[0], "config=unset", "the default account: no variable");
    assert!(report.contains(&"[--settings]".to_string()), "behind the shim: {report:?}");

    let transcript = home.join(".claude/projects/-project").join(format!("{ID}.jsonl"));
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "{\"type\":\"user\"}\n").unwrap();
    let run = format!("{pid}-1");
    let stage = Stage { daemon, peer, home, session, reports, pid, run, transcript };
    stage.hook(Signal::Started);
    stage.hook(Signal::Conversation { id: ID.into(), transcript: stage.transcript.clone() });
    stage
}

impl Stage {
    fn hook(&self, signal: Signal) {
        self.daemon.hub.agent_event(HookEvent {
            session: self.session.id.0,
            incarnation: self.session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: self.run.clone(),
            signal,
        });
    }

    fn secondary(&self) -> PathBuf {
        self.home.join(".claude-secondary")
    }

    /// The launch after the first, once there is one.
    fn relaunch(&self) -> Vec<String> {
        assert!(until(|| launches(&self.reports).len() == 2), "never started again: {:?}", launches(&self.reports));
        launches(&self.reports).into_iter().find(|(pid, _)| *pid != self.pid).unwrap().1
    }

    fn assert_moved(&self) {
        let report = self.relaunch();
        let secondary = self.secondary();
        assert_eq!(report[0], format!("config={}", secondary.display()));
        let words: Vec<&str> = report.iter().skip(1).map(|w| w.trim_matches(['[', ']'])).collect();
        let resumed = words.iter().position(|w| *w == "--resume").expect("resumed");
        // The person's model kept, the prompt it was started with not.
        assert_eq!(words[resumed..], ["--resume", ID, "--model", "opus"], "{words:?}");
        assert!(!molf_platform::process::alive(self.pid), "the first run was stopped");
        let copied = secondary.join("projects/-project").join(format!("{ID}.jsonl"));
        assert_eq!(std::fs::read_to_string(copied).unwrap(), "{\"type\":\"user\"}\n");
        let state = accounts_until(&self.peer, |a| a.moves.is_empty());
        assert_eq!(state.active.0, secondary);
    }
}

#[test]
fn an_idle_claude_moves_to_the_chosen_account_in_its_own_terminal() {
    let mut stage = stage();
    stage.hook(Signal::Done);
    stage.peer.ok(Call::SetAccount { dir: WirePath::new(stage.secondary()), provider: Provider::Claude });
    stage.assert_moved();

    // And back: the run started there says where it is, as its own
    // `SessionStart` would, and the default takes it — with no variable.
    let (pid, _) = launches(&stage.reports).into_iter().find(|(pid, _)| *pid != stage.pid).unwrap();
    let copied = stage.secondary().join("projects/-project").join(format!("{ID}.jsonl"));
    std::fs::write(&copied, "{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n").unwrap();
    stage.run = format!("{pid}-2");
    stage.hook(Signal::Started);
    stage.hook(Signal::Conversation { id: ID.into(), transcript: copied });
    stage.peer.ok(Call::SetAccount { dir: WirePath::new(stage.home.join(".claude")), provider: Provider::Claude });
    assert!(until(|| launches(&stage.reports).len() == 3), "never started a third time");
    let (_, report) = launches(&stage.reports).into_iter().find(|(p, _)| *p != stage.pid && *p != pid).unwrap();
    assert_eq!(report[0], "config=unset", "the default is no variable at all");
    assert!(report.iter().any(|w| w == &format!("[{ID}]")), "{report:?}");
    assert!(!molf_platform::process::alive(pid), "the second run was stopped");
    // What it said on the other account came back with it.
    assert_eq!(std::fs::read_to_string(&stage.transcript).unwrap(), "{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n");
}

#[test]
fn a_claude_in_the_middle_of_a_turn_moves_when_the_turn_ends() {
    let stage = stage();
    stage.hook(Signal::Prompt { text: "fix it".into() });
    stage.hook(Signal::Working);
    stage.peer.ok(Call::SetAccount { dir: WirePath::new(stage.secondary()), provider: Provider::Claude });
    let waiting = accounts_until(&stage.peer, |a| !a.moves.is_empty());
    assert_eq!(waiting.moves, [Move { session: stage.session.id, state: MoveState::AfterTurn }]);
    // A permission asked is still the turn.
    stage.hook(Signal::Waiting { what: "Bash".into() });
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(launches(&stage.reports).len(), 1, "a turn is never cut short");
    assert!(molf_platform::process::alive(stage.pid));

    stage.hook(Signal::Done);
    stage.assert_moved();
}

#[test]
fn a_project_choice_moves_only_its_sessions_and_clearing_resumes_on_the_default() {
    let mut stage = stage();
    stage.hook(Signal::Done);
    let project = stage.session.cwd.0.clone();
    let nested = folder(&project, "nested");
    stage.peer.ok(Call::SetProjectAccount {
        provider: Provider::Claude,
        folder: nested.clone().into(),
        account: Some(stage.home.join(".claude").into()),
    });
    let shell = shell_in_front(&stage.daemon._temp.path().join("fake bin"), &stage.daemon.dirs.shim_dir());
    let sibling = folder(stage.daemon._temp.path(), "project-sibling");
    let mut untouched = Vec::new();
    for cwd in [&nested, &sibling] {
        let before = launches(&stage.reports);
        let session = stage.peer.spawn_program(cwd, Some(shell.to_str().unwrap()), &[]);
        stage.peer.type_line(&session, "claude --model opus");
        assert!(until(|| launches(&stage.reports).len() == before.len() + 1));
        let (pid, _) =
            launches(&stage.reports).into_iter().find(|(pid, _)| !before.iter().any(|(old, _)| old == pid)).unwrap();
        for signal in [
            Signal::Started,
            Signal::Conversation { id: ID.into(), transcript: stage.transcript.clone() },
            Signal::Done,
        ] {
            stage.daemon.hub.agent_event(HookEvent {
                session: session.id.0,
                incarnation: session.incarnation,
                agent: molf_agents::Agent::Claude,
                run: format!("{pid}-1"),
                signal,
            });
        }
        untouched.push(pid);
    }
    stage.peer.ok(Call::SetProjectAccount {
        provider: Provider::Claude,
        folder: project.clone().into(),
        account: Some(stage.secondary().into()),
    });
    assert!(until(|| launches(&stage.reports).len() == 4));
    accounts_until(&stage.peer, |a| a.moves.is_empty());
    assert!(!molf_platform::process::alive(stage.pid));
    assert!(untouched.iter().all(|pid| molf_platform::process::alive(*pid)), "nested and sibling runs stay put");
    let (pid, report) =
        launches(&stage.reports).into_iter().find(|(pid, _)| *pid != stage.pid && !untouched.contains(pid)).unwrap();
    assert_eq!(report[0], format!("config={}", stage.secondary().display()));
    assert!(report.contains(&format!("[{ID}]")) && report.contains(&"[--resume]".into()), "{report:?}");
    assert_eq!(accounts(&stage.peer).active.0, stage.home.join(".claude"));

    stage.run = format!("{pid}-2");
    stage.hook(Signal::Started);
    stage.hook(Signal::Conversation {
        id: ID.into(),
        transcript: stage.secondary().join("projects/-project").join(format!("{ID}.jsonl")),
    });
    stage.hook(Signal::Done);
    stage.peer.ok(Call::SetProjectAccount { provider: Provider::Claude, folder: project.into(), account: None });
    assert!(until(|| launches(&stage.reports).len() == 5));
    accounts_until(&stage.peer, |a| a.moves.is_empty());
    let (_, report) = launches(&stage.reports)
        .into_iter()
        .find(|(p, _)| *p != pid && *p != stage.pid && !untouched.contains(p))
        .unwrap();
    assert_eq!(report[0], "config=unset");
    assert!(untouched.iter().all(|pid| molf_platform::process::alive(*pid)));
    assert_eq!(accounts(&stage.peer).folders.projects.len(), 1, "only the nested choice remains");
}

/// D371: choosing a Codex account touches no session — not Claude Code's
/// either: an idle Claude Code on the default stays where it is.
#[test]
fn a_codex_choice_moves_no_session() {
    let stage = stage();
    stage.hook(Signal::Done);
    std::fs::create_dir_all(stage.home.join(".codex")).unwrap();
    std::fs::create_dir_all(stage.home.join(".codex-work")).unwrap();
    std::fs::write(stage.home.join(".codex-work/auth.json"), r#"{"auth_mode":"chatgpt"}"#).unwrap();
    stage.peer.ok(Call::RefreshUsage);
    let codex = accounts_of_until(&stage.peer, Provider::Codex, |a| a.list.len() == 2);
    assert_eq!(codex.active.0, stage.home.join(".codex"));
    let work = stage.home.join(".codex-work");
    stage.peer.ok(Call::SetAccount { dir: WirePath::new(&work), provider: Provider::Codex });
    let codex = accounts_of_until(&stage.peer, Provider::Codex, |a| a.active.0 == work);
    assert!(codex.moves.is_empty());
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(launches(&stage.reports).len(), 1, "nothing was started again");
    assert!(molf_platform::process::alive(stage.pid));
    let claude = accounts(&stage.peer);
    assert_eq!((claude.active.0, claude.moves.len()), (stage.home.join(".claude"), 0));
}

/// A daemon whose terminals start with the shims and `bin` first on their
/// `PATH`, `bin` holding stand-ins for both CLIs: what a new account's
/// login runs in. The stand-ins log in by writing what the real ones would
/// write into the account's folder — Codex's with an API key, Claude Code's
/// without a token, so no usage is ever asked — and say how they were
/// started.
fn login_stage() -> (Daemon, Peer, PathBuf, PathBuf) {
    let temp = temp_dir("molf-a");
    let root = temp.path().to_path_buf();
    let (bin, reports) = (root.join("bin"), root.join("reports"));
    stand_in(&bin, &reports);
    let codex = "#!/bin/sh\n\
         if [ \"$1\" = --version ]; then echo 'codex-cli 0.163.0'; exit 0; fi\n\
         for a do [ \"$a\" = login ] && login=1; done\n\
         echo \"home=${CODEX_HOME-unset}\" > \"$REPORTS/codex\"\n\
         [ -n \"$login\" ] && printf '{\"auth_mode\":\"apikey\",\"OPENAI_API_KEY\":\"sk-test\"}' > \"$CODEX_HOME/auth.json\"\n";
    let claude = "#!/bin/sh\n\
         if [ \"$1\" = --version ]; then echo '2.1.278 (Claude Code)'; exit 0; fi\n\
         echo \"config=${CLAUDE_CONFIG_DIR-unset}\" > \"$REPORTS/claude\"\n\
         printf '{\"oauthAccount\":{\"emailAddress\":\"new@example.com\"}}' > \"$CLAUDE_CONFIG_DIR/.claude.json\"\n";
    for (name, script) in [("codex", codex), ("claude", claude)] {
        let path = bin.join(name);
        std::fs::write(&path, script.replace("$REPORTS", &reports.display().to_string())).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    let dirs = molf_platform::Dirs::new(root.join("config"), root.join("state"), root.join("run"));
    let shell = shell_in_front(&bin, &dirs.shim_dir());
    std::fs::create_dir_all(root.join("config")).unwrap();
    let json = format!(r#"{{ "terminal": {{ "shell": "{}" }} }}"#, shell.display());
    std::fs::write(root.join("config/daemon.json"), json).unwrap();
    let (daemon, home) = start_at_home_in(temp);
    shims_for(&daemon, &bin);
    assert!(daemon.dirs.shim_dir().join("codex").exists());
    let peer = connect(&daemon);
    accounts_until(&peer, |a| a.list.len() == 2);
    (daemon, peer, home, reports)
}

fn add(peer: &Peer, provider: Provider, name: &str) -> CallResult {
    peer.call(Call::AddAccount { provider, name: name.into(), title: None, cols: 100, rows: 30 })
}

/// D372, D375: "Add account…" for Codex — the folder made for its owner
/// alone, a terminal in home on that account, called as the window asked,
/// with `CODEX_HOME=… codex login` typed at its shell, and the account
/// listed once the login has written it. A `codex` typed later in that
/// terminal with nothing in front — a second try, `--device-auth` — is on
/// the new account too, never on the one in use.
#[test]
fn a_new_codex_account_is_logged_in_from_a_terminal_and_then_listed() {
    let (daemon, peer, home, reports) = login_stage();
    let title = Some("Codex login: work".to_string());
    let call =
        Call::AddAccount { provider: Provider::Codex, name: "work".into(), title: title.clone(), cols: 100, rows: 30 };
    let CallResult::Spawned { session } = peer.call(call) else { panic!("no terminal") };
    let work = home.join(".codex-work");
    let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&work).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o700);
    assert_eq!(session.cwd.0, home, "the terminal is in home");
    assert_eq!(session.user_name, title, "the window's name for it");
    let codex = accounts_of_until(&peer, Provider::Codex, |a| a.list.iter().any(|a| a.dir.0 == work));
    assert_eq!(codex.list.len(), 1, "no default: there is no ~/.codex here");
    assert_eq!(codex.list[0].usage.problem, Some(UsageProblem::ApiKey), "an API key: nothing to ask");
    let report = std::fs::read_to_string(reports.join("codex")).unwrap();
    assert_eq!(report.trim_end(), format!("home={}", work.display()));

    std::fs::remove_file(reports.join("codex")).unwrap();
    peer.type_line(&session, "codex --device-auth");
    let written = || std::fs::read_to_string(reports.join("codex")).is_ok_and(|report| report.ends_with('\n'));
    assert!(until(written), "the second codex never ran");
    let report = std::fs::read_to_string(reports.join("codex")).unwrap();
    assert_eq!(report.trim_end(), format!("home={}", work.display()), "still the new account");
    // Logged in now: the same name again is refused; a bad name always.
    let CallResult::Error(error) = add(&peer, Provider::Codex, "work") else { panic!("added twice") };
    assert_eq!(error.message.as_deref(), Some("already an account"));
    for bad in ["", "x.bak", "../evil", "a b"] {
        assert!(matches!(add(&peer, Provider::Codex, bad), CallResult::Error(_)), "{bad:?}");
    }
    assert!(!home.join(".codex-x.bak").exists());
    drop(daemon);
}

/// D372, for Claude Code: `CLAUDE_CONFIG_DIR=… claude`, where the person
/// types `/login`; its account file is enough to list it.
#[test]
fn a_new_claude_account_is_started_in_its_folder_and_then_listed() {
    let (_daemon, peer, home, reports) = login_stage();
    assert!(matches!(add(&peer, Provider::Claude, "b"), CallResult::Spawned { .. }));
    let b = home.join(".claude-b");
    // Its file may be seen half written once; the next look reads it whole.
    let claude = accounts_until(&peer, |a| a.list.iter().any(|a| a.dir.0 == b && a.email.is_some()));
    let added = claude.list.iter().find(|a| a.dir.0 == b).unwrap();
    assert_eq!(added.email.as_deref(), Some("new@example.com"));
    assert_eq!(claude.active.0, home.join(".claude"), "listed, not chosen");
    let report = std::fs::read_to_string(reports.join("claude")).unwrap();
    assert_eq!(report.trim_end(), format!("config={}", b.display()));
    assert!(Path::new(&b).is_dir());
}

impl Stage {
    fn automatic(&self) {
        let mut state = accounts(&self.peer);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        for account in &mut state.list {
            account.usage = Usage {
                problem: None,
                report: Some(UsageReport {
                    at: now,
                    five_hour: Some(Limit {
                        percent: if account.default { 95.0 } else { 10.0 },
                        resets_at: Some(now + 3600),
                    }),
                    seven_day: Some(Limit { percent: 10.0, resets_at: Some(now + 86400) }),
                    scoped: Vec::new(),
                }),
            };
        }
        // The background poller can publish its tokenless snapshot between
        // this injected report and policy evaluation. Wait for the choice,
        // not for an assumed ordering between those two producers.
        assert!(until(|| {
            self.daemon.hub.publish_accounts(
                Provider::Claude,
                state.list.clone(),
                Some((self.home.join(".claude"), true)),
            );
            accounts(&self.peer).automatic.is_some()
        }));
    }

    fn keys(&self) -> Vec<u8> {
        let (pid, _) = launches(&self.reports).into_iter().find(|(pid, _)| *pid != self.pid).unwrap();
        std::fs::read(self.reports.join(format!("keys-{pid}"))).unwrap_or_default()
    }
}

#[test]
fn automatic_move_answers_startup_consents_and_continues_a_working_turn() {
    let stage = stage_with("consents");
    stage.hook(Signal::Working);
    stage.automatic();
    assert_eq!(accounts(&stage.peer).moves[0].state, MoveState::AfterTurn);
    stage.hook(Signal::Done);
    accounts_until(&stage.peer, |a| a.moves.is_empty());
    assert_eq!(stage.keys(), b"\x1b[B\r\x1b[B\r\x1b[200~Continue where you left off.\x1b[201~\r");
    assert_eq!(std::fs::read_to_string(stage.reports.join("submitted")).unwrap(), "Continue where you left off.\n");
    assert!(!stage.reports.join("unexpected-key").exists());
    assert_eq!(accounts(&stage.peer).automatic.unwrap().moves[0].continued, Some(true));
}

#[test]
fn automatic_move_leaves_an_unknown_screen_untouched() {
    let stage = stage_with("unknown");
    stage.hook(Signal::Working);
    stage.automatic();
    stage.hook(Signal::Done);
    accounts_until(&stage.peer, |a| a.moves.iter().any(|m| m.state == MoveState::Failed { why: MoveFailure::Startup }));
    assert!(stage.keys().is_empty());
    assert!(!stage.reports.join("submitted").exists());
    assert_eq!(accounts(&stage.peer).automatic.unwrap().moves[0].continued, None);
}

#[test]
fn automatic_move_answers_consents_but_does_not_submit_to_an_idle_agent() {
    let stage = stage_with("consents");
    stage.hook(Signal::Done);
    stage.automatic();
    accounts_until(&stage.peer, |a| a.moves.is_empty());
    assert_eq!(stage.keys(), b"\x1b[B\r\x1b[B\r");
    assert!(!stage.reports.join("submitted").exists());
    assert_eq!(accounts(&stage.peer).automatic.unwrap().moves[0].continued, Some(false));
}

/// D457: a turn that ends without its `Stop` — `idle_prompt`, or the
/// title and screen after Esc — was the person's to stop. The move that
/// waited for it does not continue it.
#[test]
fn automatic_move_does_not_continue_a_turn_the_person_stopped() {
    let stage = stage_with("consents");
    stage.hook(Signal::Working);
    stage.automatic();
    assert_eq!(accounts(&stage.peer).moves[0].state, MoveState::AfterTurn);
    stage.hook(Signal::Idle);
    accounts_until(&stage.peer, |a| a.moves.is_empty());
    assert_eq!(stage.keys(), b"\x1b[B\r\x1b[B\r");
    assert!(!stage.reports.join("submitted").exists());
    assert_eq!(accounts(&stage.peer).automatic.unwrap().moves[0].continued, Some(false));
}

#[test]
fn a_limit_record_continues_even_if_the_stop_hook_already_made_the_agent_idle() {
    let stage = stage_with("consents");
    std::fs::write(&stage.transcript, "{\"type\":\"assistant\",\"isApiErrorMessage\":true,\"error\":\"rate_limit\"}\n")
        .unwrap();
    stage.hook(Signal::Done);
    stage.automatic();
    accounts_until(&stage.peer, |a| a.moves.is_empty());
    assert_eq!(std::fs::read_to_string(stage.reports.join("submitted")).unwrap(), "Continue where you left off.\n");
}

#[test]
fn a_choice_changed_during_startup_continues_only_on_the_final_account() {
    let stage = stage_with("consents");
    stage.hook(Signal::Working);
    stage.automatic();
    stage.hook(Signal::Done);
    stage.relaunch();
    stage.peer.ok(Call::SetAccount { dir: stage.home.join(".claude").into(), provider: Provider::Claude });
    accounts_until(&stage.peer, |a| a.moves.is_empty());
    assert_eq!(launches(&stage.reports).len(), 3);
    let records: Vec<_> = std::fs::read_dir(&stage.reports)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("keys-"))
        .map(|entry| std::fs::read(entry.path()).unwrap())
        .collect();
    assert_eq!(records.iter().filter(|keys| keys.windows(8).any(|w| w == b"Continue")).count(), 1);
    assert_eq!(std::fs::read_to_string(stage.reports.join("submitted")).unwrap(), "Continue where you left off.\n");
}
