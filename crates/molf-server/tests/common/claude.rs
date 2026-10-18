//! Claude Code without Claude Code: a home with two accounts and a
//! stand-in `claude` that writes down how it was started and waits to be
//! stopped. No real Claude Code runs in a test — it would spend the owner's
//! quota — and these homes hold no token, so no usage is asked either.

use std::path::{Path, PathBuf};

use molf_platform::Dirs;

use super::{Daemon, WAIT, temp_dir};

/// A conversation's id, as `SessionStart` would say it.
pub const ID: &str = "0b9e6a52-6a30-4f3e-9a33-3c1f0e4d2a11";

/// A home like the owner's server: the default account and a second one,
/// each with its address, neither with a token, and a backup beside them.
pub fn home(root: &Path) -> PathBuf {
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

/// A daemon whose home is `home` in `temp`, made if it is not there yet:
/// the second start on the same directories is a restart.
pub fn start_at_home_in(temp: tempfile::TempDir) -> (Daemon, PathBuf) {
    let home = match temp.path().join("home").is_dir() {
        true => molf_platform::system::canonical(temp.path().join("home")).unwrap(),
        false => home(temp.path()),
    };
    let mut dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    dirs.home = Some(home.clone());
    let hub = molf_server::run_in_process(dirs.clone()).expect("daemon");
    (Daemon { hub, dirs, _temp: temp }, home)
}

pub fn start_at_home() -> (Daemon, PathBuf) {
    start_at_home_in(temp_dir("molf-a"))
}

fn executable(path: &Path, script: &str) {
    std::fs::write(path, script).unwrap();
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(path, permissions).unwrap();
}

/// The stand-in `claude` in `bin`: one file per launch in `reports`, named
/// by its pid, with the account it got and its arguments.
pub fn stand_in(bin: &Path, reports: &Path) {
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
    executable(&bin.join("claude"), &script);
}

/// A shell named `sh` in `bin` that puts the shims and then `bin` first on
/// its `PATH`: what a session restarted by a new daemon also starts with,
/// so that no `claude` of this machine is ever reached.
pub fn shell_in_front(bin: &Path, shims: &Path) -> PathBuf {
    let path = bin.join("sh");
    let script = format!(
        "#!/bin/sh\nPATH='{}':'{}':\"$PATH\"\nexport PATH\nexec /bin/sh \"$@\"\n",
        shims.display(),
        bin.display()
    );
    executable(&path, &script);
    path
}

/// The shims as the daemon writes them, judged by the stand-in's version
/// rather than by whatever `claude` this machine has: one too old would
/// have its shim taken away. The later install is the one that counts.
pub fn shims_for(daemon: &Daemon, bin: &Path) {
    let (sender, installed) = std::sync::mpsc::channel();
    let hook = Path::new(env!("CARGO_BIN_EXE_molf-server"));
    molf_agents::install_with_path(&daemon.dirs.shim_dir(), &daemon.dirs.runtime, hook, bin.into(), move |r| {
        let _ = sender.send(r.len());
    })
    .unwrap();
    installed.recv_timeout(WAIT).unwrap();
    assert!(daemon.dirs.shim_dir().join("claude").exists());
}

/// Every launch so far: its pid and what it wrote.
pub fn launches(reports: &Path) -> Vec<(u32, Vec<String>)> {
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

/// The words of a launch's report after the account line, unbracketed.
pub fn words(report: &[String]) -> Vec<&str> {
    report.iter().skip(1).map(|w| w.trim_matches(['[', ']'])).collect()
}
