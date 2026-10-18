//! The Claude Code accounts of a host (D295): found in a home of the
//! test's own, chosen by a call, and a running session moved to the chosen
//! one in its own terminal — against a stand-in `claude` that only writes
//! down how it was started. No real Claude Code runs, and the usage service
//! is never asked: these homes have no credentials.

#![cfg(unix)]

mod common;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use common::*;
use molf_agents::{HookEvent, Signal};
use molf_platform::Dirs;
use molf_proto::*;

/// A home like the owner's server: the default account and a second one,
/// each with its address, neither with a token.
fn home(root: &Path) -> PathBuf {
    let home = root.join("home");
    let write = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(home.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"main@example.com"}}"#);
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    write(home.join(".claude-secondary/.claude.json"), r#"{"oauthAccount":{"emailAddress":"second@example.com"}}"#);
    write(home.join(".claude-secondary.bak/.claude.json"), "{}");
    molf_platform::system::canonical(home).unwrap()
}

fn start_at_home() -> (Daemon, PathBuf) {
    let temp = temp_dir("molf-a");
    let home = home(temp.path());
    let mut dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    dirs.home = Some(home.clone());
    let hub = molf_server::run_in_process(dirs.clone()).expect("daemon");
    (Daemon { hub, dirs, _temp: temp }, home)
}

fn accounts(peer: &Peer) -> Accounts {
    match peer.call(Call::Subscribe) {
        CallResult::State(state) => state.accounts.expect("a window is told the accounts"),
        other => panic!("{other:?}"),
    }
}

/// The accounts as the subscription last said, once `pick` likes them.
fn accounts_until(peer: &Peer, mut pick: impl FnMut(&Accounts) -> bool) -> Accounts {
    let mut last = None;
    let found = until(|| {
        let now = accounts(peer);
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
    peer.ok(Call::SetAccount { dir: WirePath::new(&secondary) });
    let changed = peer.wait_for(|u| match u {
        Update::StateChanged(StateChange { accounts: Some(accounts), .. }) => Some(accounts.active.clone()),
        _ => None,
    });
    assert_eq!(changed.map(|dir| dir.0), Some(secondary.clone()));
    let shim_reads = std::fs::read_to_string(molf_agents::account_file(&daemon.dirs.runtime)).unwrap();
    assert_eq!(shim_reads, format!("{}\n", secondary.display()));
    assert_eq!(std::fs::read_to_string(daemon.dirs.state.join("claude-account")).unwrap(), shim_reads);

    // Back to the default: the shim gets no directory at all.
    peer.ok(Call::SetAccount { dir: WirePath::new(home.join(".claude")) });
    assert_eq!(std::fs::read_to_string(molf_agents::account_file(&daemon.dirs.runtime)).unwrap(), "");

    let error = peer.error(Call::SetAccount { dir: WirePath::new(home.join(".claude-secondary.bak")) });
    assert_eq!(error.code, ErrorCode::Missing);
    peer.ok(Call::RefreshUsage);
}

/// A stand-in `claude`: writes how it was started into `reports`, one file
/// per launch named by its pid, and waits to be stopped.
fn stand_in(bin: &Path, reports: &Path) {
    std::fs::create_dir_all(bin).unwrap();
    std::fs::create_dir_all(reports).unwrap();
    let script = format!(
        "#!/bin/sh\n\
         if [ \"$1\" = --version ]; then echo '2.1.278 (Claude Code)'; exit 0; fi\n\
         {{ echo \"config=${{CLAUDE_CONFIG_DIR-unset}}\"; for a do echo \"[$a]\"; done; }} > '{reports}'/.run-$$\n\
         mv '{reports}'/.run-$$ '{reports}'/run-$$\n\
         trap 'kill $! 2>/dev/null; exit 0' TERM\n\
         sleep 600 & wait $!\n",
        reports = reports.display()
    );
    let path = bin.join("claude");
    std::fs::write(&path, script).unwrap();
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(&path, permissions).unwrap();
}

/// Every launch so far: its pid and what it wrote.
fn launches(reports: &Path) -> Vec<(u32, Vec<String>)> {
    let mut found: Vec<(u32, Vec<String>)> = std::fs::read_dir(reports)
        .unwrap()
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.strip_prefix("run-")?.parse().ok()?;
            let text = std::fs::read_to_string(entry.path()).ok()?;
            Some((pid, text.lines().map(str::to_string).collect()))
        })
        .collect();
    found.sort();
    found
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

const ID: &str = "0b9e6a52-6a30-4f3e-9a33-3c1f0e4d2a11";

/// A shell in a project folder, and `claude --model opus "fix it"` typed at
/// it: the stand-in runs behind molf's shim, on the default account, and
/// its run says which conversation it is in, as `SessionStart` would.
fn stage() -> Stage {
    let (daemon, home) = start_at_home();
    let peer = connect(&daemon);
    accounts_until(&peer, |a| a.list.len() == 2);
    let root = daemon._temp.path().to_path_buf();
    let (bin, reports) = (root.join("fake bin"), root.join("reports"));
    stand_in(&bin, &reports);
    // The shims as the daemon writes them, judged by the stand-in's version
    // rather than by whatever `claude` this machine has: one too old would
    // have its shim taken away. The later install is the one that counts.
    let (sender, installed) = std::sync::mpsc::channel();
    let hook = Path::new(env!("CARGO_BIN_EXE_molf-server"));
    molf_agents::install_with_path(&daemon.dirs.shim_dir(), &daemon.dirs.runtime, hook, bin.clone().into(), move |r| {
        let _ = sender.send(r.len());
    })
    .unwrap();
    installed.recv_timeout(WAIT).unwrap();
    assert!(daemon.dirs.shim_dir().join("claude").exists());
    let project = folder(&root, "project");
    let session = peer.spawn_program(&project, Some(sh()), &[]);
    // The stand-in right behind the shims, ahead of any real `claude`.
    let path = format!("PATH='{}':'{}':\"$PATH\"; export PATH", daemon.dirs.shim_dir().display(), bin.display());
    peer.type_line(&session, &path);
    peer.type_line(&session, "claude --model opus 'fix it'");
    if !until(|| launches(&reports).len() == 1) {
        let mut replica = peer.attach(session.id);
        peer.settle(session.id, &mut replica);
        panic!("the stand-in never started:\n{}", text_of(&replica));
    }
    let (pid, report) = launches(&reports).remove(0);
    assert_eq!(report[0], "config=unset", "the default account: no variable");
    assert!(
        report.contains(&"[--settings]".to_string()),
        "behind the shim: {report:?}; shim there: {}; agents: {:?}",
        daemon.dirs.shim_dir().join("claude").exists(),
        peer.call(Call::Agents { rescan: false })
    );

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
    stage.peer.ok(Call::SetAccount { dir: WirePath::new(stage.secondary()) });
    stage.assert_moved();

    // And back: the run started there says where it is, as its own
    // `SessionStart` would, and the default takes it — with no variable.
    let (pid, _) = launches(&stage.reports).into_iter().find(|(pid, _)| *pid != stage.pid).unwrap();
    let copied = stage.secondary().join("projects/-project").join(format!("{ID}.jsonl"));
    std::fs::write(&copied, "{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n").unwrap();
    stage.run = format!("{pid}-2");
    stage.hook(Signal::Started);
    stage.hook(Signal::Conversation { id: ID.into(), transcript: copied });
    stage.peer.ok(Call::SetAccount { dir: WirePath::new(stage.home.join(".claude")) });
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
    stage.peer.ok(Call::SetAccount { dir: WirePath::new(stage.secondary()) });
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
