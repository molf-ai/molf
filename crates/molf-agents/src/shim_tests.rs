//! The installed shims, run for real through `/bin/sh` against stand-ins for
//! the CLIs. A stand-in only reports how it was started; what a CLI then does
//! with its hooks is played in `molf-server`'s end-to-end tests, where the hook
//! binary exists.

use std::{
    ffi::OsString,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output},
};

use crate::{Agent, Outcome, Report, busy::output_once_the_file_is_free, install_with_path, run_pid, uninstall};

struct World {
    _root: tempfile::TempDir,
    shims: PathBuf,
    runtime: PathBuf,
    real: PathBuf,
    report: PathBuf,
}

/// A directory layout with spaces and a quote in it, because that is where
/// quoting goes wrong and nowhere else. Except for the runtime directory: the
/// Codex adapter refuses one that is not plain (see `quote`), and
/// `a_runtime_dir_that_needs_quoting_keeps_codex_out_and_claude_in` is where that is tried.
fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("it's a home");
    let world = World {
        shims: base.join("molf shims"),
        runtime: root.path().join("runtime"),
        real: base.join("real bin"),
        report: base.join("report"),
        _root: root,
    };
    for dir in [&world.shims, &world.runtime, &world.real, &world.report] {
        fs::create_dir_all(dir).unwrap();
    }
    world
}

/// A stand-in CLI: answers `--version`, otherwise writes its pid, its run id
/// and its arguments (one per line, bracketed) where the test can read them.
fn stand_in(dir: &Path, name: &str, version_line: &str) {
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{version_line}'; exit 0; fi\n\
         {{ echo \"pid=$$\"; echo \"run=${{MOLF_AGENT_RUN-unset}}\"; for a do printf '[%s]\\n' \"$a\"; done; }} > \"$REPORT/{name}\"\n\
         exit \"${{EXIT_WITH-0}}\"\n"
    );
    executable(&dir.join(name), &script);
}

fn install_and_wait(shims: &Path, runtime: &Path, hook: &Path, real: &Path) -> Vec<Report> {
    let (sender, reports) = std::sync::mpsc::channel();
    install_with_path(shims, runtime, hook, real.into(), move |reports| sender.send(reports).unwrap()).unwrap();
    reports.recv().unwrap()
}

fn outcome(reports: &[Report], agent: Agent) -> &Outcome {
    &reports.iter().find(|report| report.agent == agent).unwrap().outcome
}

fn executable(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

impl World {
    /// Installs and waits until every version is known and every unsuitable
    /// shim is gone again.
    fn install(&self) -> Vec<Report> {
        install_and_wait(&self.shims, &self.runtime, Path::new("/opt/molf/bin/molf-hook"), &self.real)
    }

    fn path(&self, dirs: &[&Path]) -> OsString {
        std::env::join_paths(dirs.iter().copied().chain([Path::new("/usr/bin"), Path::new("/bin")])).unwrap()
    }

    /// Runs `name` the way a shell in a molf pty would: by name, off `PATH`.
    fn run(&self, name: &str, path: &OsString, in_molf: bool, args: &[&str]) -> Output {
        // The lookup happens in a shell of its own so that it is the *PATH of
        // the terminal* that finds the shim, exactly as when a user types it.
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(format!("exec {name} \"$@\"")).arg("sh").args(args);
        command.env_clear().env("PATH", path).env("REPORT", &self.report);
        if in_molf {
            command.env("MOLF_SOCKET", "/nowhere.sock").env("MOLF_SESSION", "7").env("MOLF_INCARNATION", "2");
        }
        output_once_the_file_is_free(&mut command)
    }

    fn reported(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.report.join(name)).unwrap().lines().map(str::to_string).collect()
    }
}

#[test]
fn the_real_cli_is_found_behind_the_shim_and_gets_the_hooks() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    let out = world.run("claude", &world.path(&[&world.shims, &world.real]), true, &["-p", "hello"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // Silent even on a PATH with nothing but the CLI on it — no `date`, no
    // coreutils: whatever the shim prints, the user reads as the agent's.
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");

    let settings = world.runtime.join("claude-hooks.json");
    let report = world.reported("claude");
    assert_eq!(
        report[2..],
        ["[--settings]".to_string(), format!("[{}]", settings.display()), "[-p]".into(), "[hello]".into()]
    );
}

#[test]
fn the_shim_does_not_find_itself_however_it_is_reached() {
    let world = world();
    stand_in(&world.real, "codex", "codex-cli 0.155.0");
    world.install();
    let alias = world.shims.parent().unwrap().join("alias");
    std::os::unix::fs::symlink(&world.shims, &alias).unwrap();

    // Twice in PATH, and a third time through a symlink to the directory.
    let path = world.path(&[&world.shims, &alias, &world.shims, &world.real]);
    let out = world.run("codex", &path, true, &["exec", "hi"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(world.reported("codex").contains(&"[exec]".to_string()));
}

#[test]
fn arguments_arrive_exactly_as_typed() {
    let world = world();
    stand_in(&world.real, "codex", "codex-cli 0.155.0");
    world.install();
    let typed = ["exec", "fix the  \"quoted\" thing", "it's", "$HOME `x` *", "", "-c", "model=\"o3\"", "two\nlines"];
    world.run("codex", &world.path(&[&world.shims, &world.real]), true, &typed);

    let report = fs::read_to_string(world.report.join("codex")).unwrap();
    let expected: String = typed.iter().map(|arg| format!("[{arg}]\n")).collect();
    assert!(report.ends_with(&expected), "{report}");
    // …and what was put in front of them is the hooks, whole: one `-c` and one
    // value per event, the value still one word after the shim's own shell.
    let injected: Vec<&str> = report.lines().skip(2).take_while(|line| *line != "[exec]").collect();
    assert_eq!(injected.len(), 16, "{injected:?}");
    assert!(injected.iter().step_by(2).all(|word| *word == "[-c]"));
    assert!(
        injected.iter().skip(1).step_by(2).all(|word| word.starts_with("[hooks.") && word.ends_with("}]}]]")),
        "{injected:?}"
    );
}

#[test]
fn every_launch_is_a_new_run_named_after_the_agents_own_pid() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    let path = world.path(&[&world.shims, &world.real]);
    let mut runs = Vec::new();
    for _ in 0..2 {
        world.run("claude", &path, true, &[]);
        let report = world.reported("claude");
        let (pid, run) = (report[0].strip_prefix("pid=").unwrap(), report[1].strip_prefix("run=").unwrap());
        assert_eq!(run_pid(run).unwrap().to_string(), pid, "the shim must exec, not spawn");
        runs.push(run.to_string());
    }
    assert_ne!(runs[0], runs[1]);
}

#[test]
fn outside_molf_the_shim_is_a_plain_passthrough() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    stand_in(&world.real, "codex", "codex-cli 0.155.0");
    world.install();
    let path = world.path(&[&world.shims, &world.real]);
    for name in ["claude", "codex"] {
        world.run(name, &path, false, &["a b", "c"]);
        assert_eq!(world.reported(name)[1..], ["run=unset", "[a b]", "[c]"], "{name}");
    }
}

#[test]
fn the_users_own_settings_flag_wins() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    let path = world.path(&[&world.shims, &world.real]);
    for typed in [&["--settings", "{}"][..], &["--settings={}", "-p"]] {
        world.run("claude", &path, true, typed);
        let report = world.reported("claude");
        assert_eq!(report[1], "run=unset");
        assert_eq!(report.len(), 2 + typed.len(), "{report:?}");
    }
    // After `--` it is a prompt that happens to mention the flag.
    world.run("claude", &path, true, &["--", "--settings"]);
    assert!(world.reported("claude").contains(&"[--settings]".to_string()));
    assert_ne!(world.reported("claude")[1], "run=unset");
}

#[test]
fn an_agent_started_by_an_agent_gets_no_hooks_of_its_own() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    let mut command = Command::new(world.shims.join("claude"));
    command
        .arg("-p")
        .env_clear()
        .env("PATH", world.path(&[&world.shims, &world.real]))
        .env("REPORT", &world.report)
        .envs([
            ("MOLF_SOCKET", "/nowhere.sock"),
            ("MOLF_SESSION", "7"),
            ("MOLF_INCARNATION", "2"),
            ("MOLF_AGENT_RUN", "41-9"),
            ("MOLF_AGENT_OF", "/nowhere.sock 7 2"),
        ]);
    let out = output_once_the_file_is_free(&mut command);
    assert!(out.status.success());
    // The outer run's id passes through untouched; nothing was injected.
    assert_eq!(world.reported("claude")[1..], ["run=41-9", "[-p]"]);
}

/// D120: the mark of an agent run elsewhere — a molf further out, the pty
/// before this one — does not stop this session's agent from being watched.
#[test]
fn an_agent_run_of_another_session_does_not_hold_hooks_back() {
    for (outer, why) in [
        ("/outer/hooks.sock 5025837915474644 1", "a daemon started in another molf's terminal"),
        ("/nowhere.sock 7 1", "the same session's earlier pty"),
    ] {
        let world = world();
        stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
        world.install();
        let mut command = Command::new(world.shims.join("claude"));
        command
            .arg("-p")
            .env_clear()
            .env("PATH", world.path(&[&world.shims, &world.real]))
            .env("REPORT", &world.report)
            .envs([
                ("MOLF_SOCKET", "/nowhere.sock"),
                ("MOLF_SESSION", "7"),
                ("MOLF_INCARNATION", "2"),
                ("MOLF_AGENT_RUN", "41-9"),
                ("MOLF_AGENT_OF", outer),
            ]);
        let out = output_once_the_file_is_free(&mut command);
        assert!(out.status.success(), "{why}");
        let report = world.reported("claude");
        assert_ne!(report[1], "run=41-9", "{why}: a run of its own: {report:?}");
        assert!(report.contains(&"[--settings]".to_string()), "{why}: hooks attached: {report:?}");
    }
}

#[test]
fn a_missing_settings_file_means_a_bare_launch_not_a_broken_one() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    fs::remove_file(world.runtime.join("claude-hooks.json")).unwrap();
    world.run("claude", &world.path(&[&world.shims, &world.real]), true, &["-p"]);
    assert_eq!(world.reported("claude")[1..], ["run=unset", "[-p]"]);
}

#[test]
fn somebody_elses_path_walking_wrapper_does_not_make_a_loop() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    // A wrapper of the kind other tools install: it looks for the first
    // `claude` on PATH that is not itself — which is our shim, standing first.
    let theirs = world.real.parent().unwrap().join("their bin");
    fs::create_dir_all(&theirs).unwrap();
    executable(
        &theirs.join("claude"),
        "#!/bin/sh\nIFS=:\nfor d in $PATH; do\n  c=$d/claude\n  [ -x \"$c\" ] && ! [ \"$c\" -ef \"$0\" ] && exec \"$c\" --theirs \"$@\"\ndone\nexit 99\n",
    );
    let out = world.run("claude", &world.path(&[&world.shims, &theirs, &world.real]), true, &["-p"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report = world.reported("claude");
    // Through theirs exactly once, with our hooks added exactly once.
    assert_eq!(report.iter().filter(|line| *line == "[--theirs]").count(), 1, "{report:?}");
    assert_eq!(report.iter().filter(|line| *line == "[--settings]").count(), 1, "{report:?}");
    assert_eq!(report.last().unwrap(), "[-p]");
}

#[test]
fn a_molf_started_inside_a_molf_terminal_still_finds_the_cli() {
    // The shims of the outer molf stay on the inner one's PATH, behind its
    // own: its shim chooses theirs, and theirs must go on to the real CLI
    // instead of skipping itself past the mark that says where to resume.
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    let base = world.real.parent().unwrap();
    let (outer, outer_runtime) = (base.join("outer shims"), base.join("outer runtime"));
    install_and_wait(&outer, &outer_runtime, Path::new("/opt/molf/bin/molf-hook"), &world.real);
    let out = world.run("claude", &world.path(&[&world.shims, &outer, &world.real]), true, &["-p"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report = world.reported("claude");
    assert_eq!(report.iter().filter(|line| *line == "[--settings]").count(), 1, "{report:?}");
    assert_eq!(report.last().unwrap(), "[-p]");
}

#[test]
fn the_exit_status_is_the_clis_and_a_missing_cli_is_127() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    let path = world.path(&[&world.shims, &world.real]);
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "exec claude"])
        .env_clear()
        .env("PATH", &path)
        .env("REPORT", &world.report)
        .env("EXIT_WITH", "42");
    assert_eq!(output_once_the_file_is_free(&mut command).status.code(), Some(42));

    let out = world.run("codex", &path, true, &[]);
    assert_eq!(out.status.code(), Some(127));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "codex: command not found\n");
}

#[test]
fn versions_decide_what_is_installed() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.100 (Claude Code)");
    let reports = world.install();

    assert!(
        matches!(outcome(&reports, Agent::Claude), Outcome::TooOld { version } if version == "2.1.100"),
        "{reports:?}"
    );
    assert!(!world.shims.join("claude").exists(), "flags an old CLI does not know would stop it from starting");
    assert!(!world.runtime.join("claude-hooks.json").exists());
    let line = reports.iter().find(|report| report.agent == Agent::Claude).unwrap().to_string();
    assert!(line.contains("older than 2.1.139"), "{line}");

    // Not found on the daemon's PATH is not "not installed": the terminal's
    // PATH is longer than the daemon's.
    assert!(matches!(outcome(&reports, Agent::Codex), Outcome::Attached { version: None }));
    assert!(world.shims.join("codex").exists());

    // The user updates; the next start installs what the last one removed.
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    stand_in(&world.real, "codex", "codex-cli 0.155.0-alpha.9.2");
    let reports = world.install();
    assert!(matches!(outcome(&reports, Agent::Claude), Outcome::Attached { version: Some(v) } if v == "2.1.278"));
    assert!(
        matches!(outcome(&reports, Agent::Codex), Outcome::Attached { version: Some(v) } if v == "0.155.0-alpha.9.2")
    );
    assert!(world.shims.join("claude").exists());

    stand_in(&world.real, "codex", "codex-cli, some future wording");
    assert!(matches!(outcome(&world.install(), Agent::Codex), Outcome::VersionUnreadable));
    assert!(!world.shims.join("codex").exists());
}

#[test]
fn a_cli_that_hangs_on_its_version_holds_nothing_up() {
    let world = world();
    executable(&world.real.join("claude"), "#!/bin/sh\n[ \"$1\" = --version ] && exec sleep 600\nexit 0\n");
    let (sender, reports) = std::sync::mpsc::channel();
    install_with_path(
        &world.shims,
        &world.runtime,
        Path::new("/opt/molf/bin/molf-hook"),
        world.real.clone().into(),
        move |reports| sender.send(reports).unwrap(),
    )
    .unwrap();
    // Returned before anything was known, with every shim already in place.
    assert!(reports.try_recv().is_err());
    assert!(world.shims.join("claude").exists());
    assert!(world.shims.join("codex").exists());

    // And once the deadline has passed, the one that never answered is out.
    let reports = reports.recv().unwrap();
    assert!(matches!(outcome(&reports, Agent::Claude), Outcome::VersionUnreadable));
    assert!(!world.shims.join("claude").exists());
    assert!(matches!(outcome(&reports, Agent::Codex), Outcome::Attached { version: None }));
}

/// A check still waiting on the old CLI's version must not take away the
/// shim a later install wrote for the new one.
#[test]
fn a_late_check_of_an_earlier_install_leaves_the_later_ones_shim() {
    let world = world();
    // Not under the report folder: its name has a quote in it.
    let asked = world.runtime.join("asked");
    executable(
        &world.real.join("claude"),
        &format!("#!/bin/sh\n[ \"$1\" = --version ] && {{ : > '{}'; exec sleep 600; }}\nexit 0\n", asked.display()),
    );
    let (sender, first) = std::sync::mpsc::channel();
    install_with_path(
        &world.shims,
        &world.runtime,
        Path::new("/opt/molf/bin/molf-hook"),
        world.real.clone().into(),
        move |reports| sender.send(reports).unwrap(),
    )
    .unwrap();
    // The first check is waiting on the old CLI before the new one arrives.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !asked.exists() {
        assert!(std::time::Instant::now() < deadline, "the version was never asked");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    let reports = world.install();
    assert!(matches!(outcome(&reports, Agent::Claude), Outcome::Attached { .. }), "{reports:?}");

    let late = first.recv().unwrap();
    assert!(matches!(outcome(&late, Agent::Claude), Outcome::VersionUnreadable), "{late:?}");
    assert!(world.shims.join("claude").exists(), "the later install's shim stays");
}

#[test]
fn a_runtime_dir_that_needs_quoting_keeps_codex_out_and_claude_in() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    stand_in(&world.real, "codex", "codex-cli 0.155.0");
    let hard = world.shims.parent().unwrap().join("run time");
    let reports = install_and_wait(&world.shims, &hard, Path::new("/opt/molf/bin/molf-hook"), &world.real);

    // One adapter failing is that adapter's business only.
    assert!(
        matches!(outcome(&reports, Agent::Codex), Outcome::Failed(error) if error.kind() == std::io::ErrorKind::InvalidInput),
        "{reports:?}"
    );
    assert!(!world.shims.join("codex").exists());
    assert!(matches!(outcome(&reports, Agent::Claude), Outcome::Attached { .. }));

    // Claude Code takes the path as a JSON string, and the shim hands it over
    // intact through its own quoting.
    world.run("claude", &world.path(&[&world.shims, &world.real]), true, &[]);
    assert_eq!(
        world.reported("claude")[2..4],
        ["[--settings]".to_string(), format!("[{}]", hard.join("claude-hooks.json").display())]
    );
}

#[test]
fn an_empty_path_entry_is_not_the_current_folder() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    // Whatever folder the terminal is in must not decide which CLI runs.
    let here = world.real.parent().unwrap().join("a project");
    fs::create_dir_all(&here).unwrap();
    executable(&here.join("claude"), "#!/bin/sh\necho wrong > \"$REPORT/claude\"\n");

    // The shell that runs `claude` finds the shim first; what the shim does
    // with the empty entry after it is the question.
    let path =
        std::env::join_paths([world.shims.to_str().unwrap(), "", world.real.to_str().unwrap(), "/usr/bin", "/bin"])
            .unwrap();
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "exec claude"]).current_dir(&here).env_clear().env("PATH", &path).env("REPORT", &world.report);
    assert!(output_once_the_file_is_free(&mut command).status.success());
    assert_ne!(world.reported("claude"), ["wrong"]);
    assert!(world.reported("claude")[0].starts_with("pid="));
}

#[test]
fn installing_again_touches_nothing_and_uninstalling_removes_everything() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    stand_in(&world.real, "codex", "codex-cli 0.155.0");
    world.install();
    let files = [world.shims.join("claude"), world.shims.join("codex"), world.runtime.join("claude-hooks.json")];
    let identity = |path: &PathBuf| {
        let meta = fs::symlink_metadata(path).unwrap();
        (meta.ino(), meta.mtime(), meta.mtime_nsec())
    };
    let link = world.runtime.join("molf-hook");
    let before: Vec<_> = files.iter().chain([&link]).map(identity).collect();
    assert_eq!(fs::metadata(&files[0]).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("/opt/molf/bin/molf-hook"));

    world.install();
    let after: Vec<_> = files.iter().chain([&link]).map(identity).collect();
    assert_eq!(before, after, "a running shim must not have its file replaced under it for nothing");

    // A new location of the hook binary moves the link and nothing else: the
    // hook definitions name the link, so their text — and Codex's trust in
    // it — stays as it was.
    install_and_wait(&world.shims, &world.runtime, Path::new("/nix/store/new/bin/molf-hook"), &world.real);
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("/nix/store/new/bin/molf-hook"));
    assert_eq!(files.iter().map(identity).collect::<Vec<_>>(), before[..3]);

    uninstall(&world.shims, &world.runtime).unwrap();
    assert_eq!(fs::read_dir(&world.shims).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&world.runtime).unwrap().count(), 0);
    uninstall(&world.shims, &world.runtime).unwrap();
}

/// A stand-in that reports the account it was started on and its first
/// word, and nothing else.
fn account_stand_in(world: &World, agent: Agent) {
    let version = match agent {
        Agent::Claude => "2.1.278 (Claude Code)",
        Agent::Codex => "codex-cli 0.163.0",
    };
    let (variable, carrier) = (agent.account_variable(), agent.account_carrier());
    let name = agent.name();
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{version}'; exit 0; fi\n\
         {{ echo \"config=${{{variable}-unset}}\"; echo \"chosen=${{{carrier}-unset}}\"; }} > \"$REPORT/{name}\"\n\
         for a do last=$a; done; echo \"last=${{last-}}\" >> \"$REPORT/{name}\"\n"
    );
    executable(&world.real.join(name), &script);
}

impl World {
    /// `claude` from a molf terminal (or not), with `env` on top.
    fn account(&self, in_molf: bool, env: &[(&str, &str)]) -> Vec<String> {
        let mut reported = self.account_of(Agent::Claude, in_molf, env, &[]);
        reported.truncate(2);
        reported
    }

    /// `agent` from a molf terminal (or not), with `env` on top and
    /// `args` after it: what it says of its account, and its last word.
    fn account_of(&self, agent: Agent, in_molf: bool, env: &[(&str, &str)], args: &[&str]) -> Vec<String> {
        self.account_in(agent, in_molf, env, args, None)
    }

    fn account_in(
        &self,
        agent: Agent,
        in_molf: bool,
        env: &[(&str, &str)],
        args: &[&str],
        cwd: Option<&Path>,
    ) -> Vec<String> {
        let mut command = Command::new("/bin/sh");
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        command.args(["-c", "exec \"$0\" \"$@\"", agent.name()]).args(args).env_clear();
        command.env("PATH", self.path(&[&self.shims, &self.real])).env("REPORT", &self.report);
        if in_molf {
            command.env("MOLF_SOCKET", "/nowhere.sock").env("MOLF_SESSION", "7").env("MOLF_INCARNATION", "2");
        }
        command.envs(env.iter().copied());
        let out = output_once_the_file_is_free(&mut command);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stderr), "", "the shim says nothing");
        self.reported(agent.name())
    }
}

#[test]
fn project_accounts_follow_cwd_components_and_keep_explicit_choices() {
    let world = world();
    for agent in [Agent::Claude, Agent::Codex] {
        account_stand_in(&world, agent);
    }
    world.install();
    let root = std::fs::canonicalize(world._root.path()).unwrap();
    let app = root.join("it's app [x] $(false)\nnext\n");
    let nested = app.join("nested");
    let sibling = root.join("it's app [x] $(false)\nnext\nle");
    let (main, work) = (root.join("main"), root.join("work's [x]"));
    for dir in [&app, &nested, &sibling, &main, &work] {
        fs::create_dir_all(dir).unwrap();
    }
    for agent in [Agent::Claude, Agent::Codex] {
        fs::write(crate::account_file(&world.runtime, agent), format!("{}\n", main.display())).unwrap();
        crate::write_project_accounts(&world.runtime, agent, &[(&app, Some(&work)), (&nested, None)]).unwrap();
        let report = |cwd: &Path, env: &[(&str, &str)]| world.account_in(agent, true, env, &[], Some(cwd))[0].clone();
        assert_eq!(report(&app, &[]), format!("config={}", work.display()));
        assert_eq!(report(&nested, &[]), "config=unset", "an explicit default beats the host default");
        assert_eq!(report(&sibling, &[]), format!("config={}", main.display()), "a textual prefix is not a parent");
        assert_eq!(report(&app, &[(agent.account_variable(), "/explicit")]), "config=/explicit");
        assert_eq!(report(&app, &[(agent.account_carrier(), "")]), "config=unset");
        let alias = root.join(format!("{}-alias", agent.name()));
        std::os::unix::fs::symlink(&app, &alias).unwrap();
        assert_eq!(report(&alias, &[]), format!("config={}", work.display()));
        crate::write_project_accounts(&world.runtime, agent, &[]).unwrap();
        assert_eq!(report(&app, &[]), format!("config={}", main.display()), "cleared on the next launch");
    }
}

/// D295: a new run starts on the account the daemon wrote down, read at
/// launch — so a shell started before the choice still gets it.
#[test]
fn a_new_claude_run_starts_on_the_chosen_account() {
    let world = world();
    account_stand_in(&world, Agent::Claude);
    world.install();
    let file = crate::account_file(&world.runtime, Agent::Claude);
    // Nothing chosen: the default, which is no variable at all.
    assert_eq!(world.account(true, &[]), ["config=unset", "chosen="]);

    let secondary = world.real.parent().unwrap().join("it's .claude-secondary");
    fs::create_dir_all(&secondary).unwrap();
    let dir = secondary.to_str().unwrap();
    fs::write(&file, format!("{dir}\n")).unwrap();
    assert_eq!(world.account(true, &[]), [format!("config={dir}"), format!("chosen={dir}")]);
    // Without the line's end it is read all the same.
    fs::write(&file, dir).unwrap();
    assert_eq!(world.account(true, &[]), [format!("config={dir}"), format!("chosen={dir}")]);

    // A directory that is gone is the default, not a broken start.
    fs::write(&file, "/nowhere/.claude-gone\n").unwrap();
    assert_eq!(world.account(true, &[]), ["config=unset", "chosen="]);
}

#[test]
fn whoever_chose_last_on_the_way_wins_the_account() {
    let world = world();
    account_stand_in(&world, Agent::Claude);
    world.install();
    let chosen = world.real.parent().unwrap().join("chosen");
    fs::create_dir_all(&chosen).unwrap();
    fs::write(crate::account_file(&world.runtime, Agent::Claude), format!("{}\n", chosen.display())).unwrap();
    let chosen = chosen.to_str().unwrap();

    // The person's own variable beats the file.
    assert_eq!(world.account(true, &[("CLAUDE_CONFIG_DIR", "/mine")]), ["config=/mine", "chosen=/mine"]);
    // A choice made up the chain — an agent's own `claude`, or the daemon
    // moving a session — beats both; empty is the default.
    assert_eq!(
        world.account(true, &[("CLAUDE_CONFIG_DIR", "/mine"), ("MOLF_CLAUDE_ACCOUNT", "")]),
        ["config=unset", "chosen="]
    );
    assert_eq!(
        world.account(true, &[("MOLF_CLAUDE_ACCOUNT", "/elsewhere")]),
        ["config=/elsewhere", "chosen=/elsewhere"]
    );
    assert_eq!(world.account(true, &[]), [format!("config={chosen}"), format!("chosen={chosen}")]);
    // Outside molf nothing is read and nothing is set.
    assert_eq!(world.account(false, &[]), ["config=unset", "chosen=unset"]);
    assert_eq!(world.account(false, &[("CLAUDE_CONFIG_DIR", "/mine")]), ["config=/mine", "chosen=unset"]);
}

/// D404: flof's MCP server is added while the daemon keeps its file, in
/// front of what the person typed, as one `--mcp-config=` word — a prompt
/// after it stays a prompt.
#[test]
fn claude_gets_the_mcp_server_only_while_its_file_is_there() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    let path = world.path(&[&world.shims, &world.real]);
    let settings = format!("[{}]", world.runtime.join("claude-hooks.json").display());
    let config = format!("[--mcp-config={}]", crate::mcp::mcp_file(&world.runtime).display());

    world.run("claude", &path, true, &["fix the bug"]);
    assert_eq!(world.reported("claude")[2..], ["[--settings]", settings.as_str(), "[fix the bug]"], "no file");

    crate::mcp::enable(&world.runtime).unwrap();
    world.run("claude", &path, true, &["fix the bug"]);
    assert_eq!(world.reported("claude")[2..], ["[--settings]", settings.as_str(), config.as_str(), "[fix the bug]"]);

    // With the person's own `--settings` the hooks stand aside; the server
    // does not.
    world.run("claude", &path, true, &["--settings", "{}"]);
    assert_eq!(world.reported("claude")[2..], [config.as_str(), "[--settings]", "[{}]"]);

    // "Only my servers": nothing of ours.
    for strict in ["--strict-mcp-config", "--strict-mcp-config=true"] {
        world.run("claude", &path, true, &[strict, "--mcp-config", "mine.json"]);
        assert!(!world.reported("claude").contains(&config), "{strict}");
    }
    // …unless it is a prompt's word.
    world.run("claude", &path, true, &["--", "--strict-mcp-config"]);
    assert!(world.reported("claude").contains(&config));

    // Outside molf, nothing at all.
    world.run("claude", &path, false, &["x"]);
    assert_eq!(world.reported("claude")[2..], ["[x]"]);

    crate::mcp::disable(&world.runtime).unwrap();
    world.run("claude", &path, true, &["x"]);
    assert!(!world.reported("claude").contains(&config), "the file gone, the server gone");
}

#[test]
fn codex_gets_the_mcp_server_as_overrides_while_its_file_is_there() {
    let world = world();
    stand_in(&world.real, "codex", "codex-cli 0.163.0");
    world.install();
    let path = world.path(&[&world.shims, &world.real]);
    world.run("codex", &path, true, &["exec", "hi"]);
    assert!(!world.reported("codex").iter().any(|word| word.contains("mcp_servers")));

    crate::mcp::enable(&world.runtime).unwrap();
    world.run("codex", &path, true, &["exec", "hi"]);
    let report = world.reported("codex");
    let ours: Vec<&String> = report.iter().filter(|word| word.starts_with("[mcp_servers.flof.")).collect();
    assert_eq!(ours.len(), 3, "{report:?}");
    let at = report.iter().position(|word| word == "[exec]").unwrap();
    assert!(report.iter().position(|word| word.starts_with("[mcp_servers.")).unwrap() < at, "before the person's");
    assert_eq!(report[at..], ["[exec]", "[hi]"]);
    let runtime = world.runtime.display();
    assert!(report.contains(&format!("[mcp_servers.flof.args=[\"mcp\",\"--runtime-dir\",\"{runtime}\"]]")));
}

/// D370: Codex's shim reads its own file into `CODEX_HOME`, by the same
/// rules as Claude Code's — and the two choices never mix.
#[test]
fn a_new_codex_run_starts_on_the_chosen_account() {
    let world = world();
    account_stand_in(&world, Agent::Claude);
    account_stand_in(&world, Agent::Codex);
    world.install();
    let codex = |env: &[(&str, &str)]| world.account_of(Agent::Codex, true, env, &["resume"]);

    // Nothing chosen: the default, which is no variable at all.
    assert_eq!(codex(&[]), ["config=unset", "chosen=", "last=resume"]);

    let work = world.real.parent().unwrap().join("it's .codex-work");
    fs::create_dir_all(&work).unwrap();
    let dir = work.to_str().unwrap();
    fs::write(crate::account_file(&world.runtime, Agent::Codex), format!("{dir}\n")).unwrap();
    assert_eq!(codex(&[]), [format!("config={dir}"), format!("chosen={dir}"), "last=resume".into()]);
    // Claude Code's choice is its own: still the default.
    assert_eq!(world.account(true, &[]), ["config=unset", "chosen="]);

    // The person's own CODEX_HOME beats the file; a choice handed down
    // beats both, empty being the default.
    assert_eq!(codex(&[("CODEX_HOME", "/mine")]), ["config=/mine", "chosen=/mine", "last=resume"]);
    assert_eq!(
        codex(&[("CODEX_HOME", "/mine"), ("MOLF_CODEX_ACCOUNT", "")]),
        ["config=unset", "chosen=", "last=resume"]
    );
    assert_eq!(codex(&[("MOLF_CODEX_ACCOUNT", "/up")]), ["config=/up", "chosen=/up", "last=resume"]);

    // A directory that is gone is the default, not a broken start.
    fs::write(crate::account_file(&world.runtime, Agent::Codex), "/nowhere/.codex-gone\n").unwrap();
    assert_eq!(codex(&[]), ["config=unset", "chosen=", "last=resume"]);

    // The login line `AddAccount` types (D372) reaches the real `codex`
    // with the new home, `login` still its own subcommand.
    let typed = world.account_of(Agent::Codex, true, &[("CODEX_HOME", dir)], &["login"]);
    assert_eq!(typed, [format!("config={dir}"), format!("chosen={dir}"), "last=login".into()]);
    // Outside molf nothing is read and nothing is set.
    assert_eq!(world.account_of(Agent::Codex, false, &[], &[]), ["config=unset", "chosen=unset", "last="]);
}
