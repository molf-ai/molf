//! The Unix half: the shim is a `/bin/sh` script, the stand-in another one,
//! and Codex hands a hook to `sh -c`.

use std::{
    ffi::OsString,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

use super::{Bench, Launch, SERVER, assert_silent_success};

#[path = "../../../molf-agents/src/busy.rs"]
mod busy;

/// A link named `molf-hook` to the server, for the tests that call the hook
/// by hand the way an agent does.
pub fn hook() -> &'static Path {
    static LINK: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("hook-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("molf-hook");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(SERVER, &link).unwrap();
        link
    });
    &LINK
}

/// Nothing a cleared environment lacks on Unix.
pub fn base_env() -> Vec<(&'static str, OsString)> {
    Vec::new()
}

/// Nothing to build: the shim is a script the daemon writes.
pub fn prepare() {}

/// Nothing to warm: a program's first start costs no more than the next.
pub fn warm(_runtime: &Path) {}

/// A script that answers `--version` and otherwise writes down its argv and
/// run.
pub fn stand_in(dir: &Path, name: &str, version: &str) {
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{version}'; exit 0; fi\n\
         printf '%s\\0' \"$@\" > \"$REPORT/argv\"\nprintf %s \"$MOLF_AGENT_RUN\" > \"$REPORT/run\"\n"
    );
    std::fs::write(dir.join(name), script).unwrap();
    std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn path(shims: &Path, real: &Path) -> OsString {
    std::env::join_paths([shims, real, Path::new("/usr/bin"), Path::new("/bin")]).unwrap()
}

pub fn launch(bench: &Bench, name: &str, args: &[&str]) -> Launch {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(format!("exec {name} \"$@\"")).arg("sh").args(args);
    command.env_clear().env("PATH", &bench.path).env("REPORT", bench.root.path()).envs(bench.session_env());
    assert_silent_success(&busy::output_once_the_file_is_free(&mut command));
    let argv = std::fs::read_to_string(bench.root.path().join("argv")).unwrap();
    Launch {
        argv: argv.split_terminator('\0').map(str::to_string).collect(),
        run: std::fs::read_to_string(bench.root.path().join("run")).unwrap(),
    }
}

/// How Codex runs a hook's command on Unix: one string to the shell.
pub fn codex_shell(command: &str) -> Command {
    let mut shell = Command::new("/bin/sh");
    shell.arg("-c").arg(command);
    shell
}
