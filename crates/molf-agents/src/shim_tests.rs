//! The installed shims, run for real through `/bin/sh` against stand-ins for
//! the CLIs. A stand-in only reports how it was started; what a CLI then does
//! with its hooks is played in `molf-hook`'s end-to-end tests, where the hook
//! binary exists.

use std::{
    ffi::OsString,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output},
};

use crate::{AdapterNote, install_with_path, run_pid, uninstall};

struct World {
    _root: tempfile::TempDir,
    shims: PathBuf,
    runtime: PathBuf,
    real: PathBuf,
    report: PathBuf,
}

/// A directory layout with spaces and a quote in it, because that is where
/// quoting goes wrong and nowhere else.
fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("it's a home");
    let world = World {
        shims: base.join("molf shims"),
        runtime: base.join("run time"),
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

/// See `files::write_if_changed`: these tests exec a script microseconds after
/// writing it while their neighbours fork, which is the one way to meet
/// `ETXTBSY`. It says nothing about the shim, so it is waited out.
fn output_once_the_file_is_free(command: &mut Command) -> Output {
    loop {
        match command.output() {
            // Busy for a shell that was asked to run it…
            Ok(output) if String::from_utf8_lossy(&output.stderr).contains("Text file busy") => {}
            Ok(output) => return output,
            // …and busy for us.
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {}
            Err(error) => panic!("{error}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn executable(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

impl World {
    fn install(&self) -> crate::Installed {
        install_with_path(
            &self.shims,
            &self.runtime,
            Path::new("/opt/molf/bin/molf-hook"),
            self.real.as_os_str(),
        )
        .unwrap()
    }

    fn path(&self, dirs: &[&Path]) -> OsString {
        std::env::join_paths(dirs.iter().copied().chain([Path::new("/usr/bin"), Path::new("/bin")])).unwrap()
    }

    /// Runs `name` the way a shell in a molf pty would: by name, off `PATH`.
    fn run(&self, name: &str, path: &OsString, in_molf: bool, args: &[&str]) -> Output {
        // The lookup happens in a shell of its own so that it is the *PATH of
        // the terminal* that finds the shim, exactly as when a user types it.
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!("exec {name} \"$@\""))
            .arg("sh")
            .args(args);
        command.env_clear().env("PATH", path).env("REPORT", &self.report);
        if in_molf {
            command
                .env("MOLF_SOCKET", "/nowhere.sock")
                .env("MOLF_SESSION", "7")
                .env("MOLF_INCARNATION", "2");
        }
        output_once_the_file_is_free(&mut command)
    }

    fn reported(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.report.join(name))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }
}

#[test]
fn the_real_cli_is_found_behind_the_shim_and_gets_the_hooks() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    world.install();
    let out = world.run(
        "claude",
        &world.path(&[&world.shims, &world.real]),
        true,
        &["-p", "hello"],
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // Silent even on a PATH with nothing but the CLI on it — no `date`, no
    // coreutils: whatever the shim prints, the user reads as the agent's.
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");

    let settings = world.runtime.join("claude-hooks.json");
    let report = world.reported("claude");
    assert_eq!(
        report[2..],
        [
            "[--settings]".to_string(),
            format!("[{}]", settings.display()),
            "[-p]".into(),
            "[hello]".into()
        ]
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
    let typed = [
        "exec",
        "fix the  \"quoted\" thing",
        "it's",
        "$HOME `x` *",
        "",
        "-c",
        "model=\"o3\"",
        "two\nlines",
    ];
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
        injected
            .iter()
            .skip(1)
            .step_by(2)
            .all(|word| word.starts_with("[hooks.") && word.ends_with("}]}]]")),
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
        let (pid, run) = (
            report[0].strip_prefix("pid=").unwrap(),
            report[1].strip_prefix("run=").unwrap(),
        );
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
        ]);
    let out = output_once_the_file_is_free(&mut command);
    assert!(out.status.success());
    // The outer run's id passes through untouched; nothing was injected.
    assert_eq!(world.reported("claude")[1..], ["run=41-9", "[-p]"]);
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
    let out = world.run(
        "claude",
        &world.path(&[&world.shims, &theirs, &world.real]),
        true,
        &["-p"],
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report = world.reported("claude");
    // Through theirs exactly once, with our hooks added exactly once.
    assert_eq!(
        report.iter().filter(|line| *line == "[--theirs]").count(),
        1,
        "{report:?}"
    );
    assert_eq!(
        report.iter().filter(|line| *line == "[--settings]").count(),
        1,
        "{report:?}"
    );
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
    let installed = world.install();
    assert!(installed.env.is_empty());

    let claude = &installed.adapters[0];
    assert_eq!(
        (claude.name, claude.version.as_deref(), claude.supported),
        ("claude", Some("2.1.100"), false)
    );
    assert_eq!(
        claude.note,
        Some(AdapterNote::TooOld {
            minimum: "2.1.139".into()
        })
    );
    assert!(
        !world.shims.join("claude").exists(),
        "flags an old CLI does not know would stop it from starting"
    );

    // Not found on the daemon's PATH is not "not installed": the terminal's
    // PATH is longer than the daemon's.
    let codex = &installed.adapters[1];
    assert_eq!(
        (codex.name, codex.version.as_deref(), codex.supported),
        ("codex", None, true)
    );
    assert_eq!(codex.note, Some(AdapterNote::NotFound));
    assert!(world.shims.join("codex").exists());

    // The user updates; the next start installs what the last one removed.
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    stand_in(&world.real, "codex", "codex-cli 0.155.0-alpha.9.2");
    let installed = world.install();
    assert_eq!(installed.adapters[0].note, None);
    assert_eq!(installed.adapters[0].version.as_deref(), Some("2.1.278"));
    assert_eq!(installed.adapters[1].version.as_deref(), Some("0.155.0-alpha.9.2"));
    assert_eq!(installed.adapters[1].note, Some(AdapterNote::NeedsReviewInCli));
    assert!(world.shims.join("claude").exists());

    stand_in(&world.real, "codex", "codex-cli, some future wording");
    assert_eq!(world.install().adapters[1].note, Some(AdapterNote::VersionUnreadable));
    assert!(!world.shims.join("codex").exists());
}

#[test]
fn installing_again_touches_nothing_and_uninstalling_removes_everything() {
    let world = world();
    stand_in(&world.real, "claude", "2.1.278 (Claude Code)");
    stand_in(&world.real, "codex", "codex-cli 0.155.0");
    world.install();
    let files = [
        world.shims.join("claude"),
        world.shims.join("codex"),
        world.runtime.join("claude-hooks.json"),
    ];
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
    assert_eq!(
        before, after,
        "a running shim must not have its file replaced under it for nothing"
    );

    // A new location of the hook binary moves the link and nothing else: the
    // hook definitions name the link, so their text — and Codex's trust in
    // it — stays as it was.
    install_with_path(
        &world.shims,
        &world.runtime,
        Path::new("/nix/store/new/bin/molf-hook"),
        world.real.as_os_str(),
    )
    .unwrap();
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("/nix/store/new/bin/molf-hook"));
    assert_eq!(files.iter().map(identity).collect::<Vec<_>>(), before[..3]);

    uninstall(&world.shims, &world.runtime).unwrap();
    assert_eq!(fs::read_dir(&world.shims).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&world.runtime).unwrap().count(), 0);
    uninstall(&world.shims, &world.runtime).unwrap();
}
