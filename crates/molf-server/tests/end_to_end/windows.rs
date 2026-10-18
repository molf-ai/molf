//! The Windows half: the shim is a copy of `molf-shim.exe` under the CLI's
//! name, its settings beside it; `molf-hook.exe` is a hard link to this
//! package's `molf-server.exe`.
//!
//! The stand-in CLI is a `.cmd` file, because that is what npm puts on `PATH`
//! for both Claude Code and Codex: the shim has to find it through `PATHEXT`
//! and hand it arguments through `cmd.exe`, where a quote too many exposes
//! the rest of the line to the shell. The stand-in writes down its raw
//! argument tail; the test splits it as the C runtime of `node.exe` behind
//! the npm script would. Codex runs a hook as one string through
//! `%COMSPEC% /C` (`codex-rs/hooks/src/engine/command_runner.rs`).
//!
//! `molf-shim.exe` must lie beside `molf-server.exe`, where the daemon looks
//! for it. Cargo builds another package's program for that package's tests
//! only, so the first bench builds it, as the live layer builds the window.

use std::{
    ffi::OsString,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

use super::{Bench, Launch, SERVER, assert_silent_success, bench};

/// `molf-hook.exe` for the hooks a test runs by hand. A hard link, as the
/// daemon makes it: a symlink needs Developer Mode.
pub fn hook() -> &'static Path {
    static LINK: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        // The shim's build first: a compile beside the tests that time a
        // hook made every process start on a fresh stand take seconds.
        prepare();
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

/// `molf-shim.exe` beside the server, built once per test binary into the
/// same target directory and profile.
pub fn prepare() {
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

/// The hook link the daemon made for this bench, started once untimed: the
/// first start of a program at a new path is Windows' cost, not the hook's
/// — two seconds on the stand, and more than ten on a fresh one with every
/// bench's link waiting its turn.
pub fn warm(runtime: &Path) {
    let _ = Command::new(runtime.join("molf-hook.exe")).env_clear().envs(base_env()).output();
}

/// A `.cmd` that answers `--version` and otherwise writes down its raw
/// argument tail and run. `echo(` prints an empty tail as an empty line, not
/// "ECHO is off.".
pub fn stand_in(dir: &Path, name: &str, version: &str) {
    let script = format!(
        "@echo off\r\n\
         if \"%~1\"==\"--version\" (echo {version}& exit /b 0)\r\n\
         >\"%REPORT%\\tail\" echo(%*\r\n\
         >\"%REPORT%\\run\" echo(%MOLF_AGENT_RUN%\r\n"
    );
    std::fs::write(dir.join(format!("{name}.cmd")), script).unwrap();
}

pub fn path(shims: &Path, real: &Path) -> OsString {
    let windows = system_root();
    std::env::join_paths([shims.to_path_buf(), real.to_path_buf(), windows.join("System32"), windows]).unwrap()
}

fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
}

/// What every Windows process expects to find, whatever else is cleared:
/// Winsock and `cmd.exe` both read these.
pub fn base_env() -> Vec<(&'static str, OsString)> {
    let windows = system_root();
    vec![("SystemRoot", windows.clone().into()), ("ComSpec", windows.join(r"System32\cmd.exe").into())]
}

/// `name` typed at a `cmd.exe` prompt in a session: the shim's `.exe` is
/// first on `PATH`, the real `.cmd` after it.
pub fn launch(bench: &Bench, name: &str, args: &[&str]) -> Launch {
    let output = command(bench, name, args).envs(bench.session_env()).output().unwrap();
    assert_silent_success(&output);
    Launch { argv: split(&read(bench, "tail")), run: read(bench, "run") }
}

fn command(bench: &Bench, name: &str, args: &[&str]) -> Command {
    let mut command = Command::new(system_root().join(r"System32\cmd.exe"));
    command
        .args(["/d", "/c", name])
        .args(args)
        .env_clear()
        .envs(base_env())
        .env("PATH", &bench.path)
        .env("PATHEXT", ".COM;.EXE;.BAT;.CMD")
        .env("REPORT", bench.root.path());
    command
}

fn read(bench: &Bench, name: &str) -> String {
    let text = std::fs::read_to_string(bench.root.path().join(name)).unwrap();
    text.strip_suffix("\r\n").unwrap_or(&text).to_string()
}

/// How Codex runs a hook's command on Windows: `%COMSPEC% /C`, the command
/// wrapped in one more pair of quotes, verbatim, as Codex's command runner
/// does.
pub fn codex_shell(hook: &str) -> Command {
    let mut command = Command::new(system_root().join(r"System32\cmd.exe"));
    command.arg("/C").raw_arg(format!("\"{hook}\""));
    command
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

#[test]
fn the_runtime_split_is_the_one_node_sees() {
    assert_eq!(split(r#"a "b c" d"#), ["a", "b c", "d"]);
    assert_eq!(split(r#""say ""hi""" x"#), [r#"say "hi""#, "x"]);
    assert_eq!(split(r#"C:\a\ "C:\b c\\" \"q"#), [r"C:\a\", r"C:\b c\", r#""q"#]);
    assert_eq!(split(r#""" x"#), ["", "x"]);
    assert!(split("  ").is_empty());
}

/// Outside molf the shim adds nothing and hands the CLI's exit code back
/// whole — a crash's code does not fit in a byte.
#[test]
fn outside_molf_the_cli_runs_bare_and_its_code_comes_back() {
    let _one = super::one_at_a_time();
    let bench = bench();
    assert_silent_success(&command(&bench, "claude", &["--x", "two words"]).output().unwrap());
    assert_eq!(split(&read(&bench, "tail")), ["--x", "two words"]);
    assert_eq!(read(&bench, "run"), "", "no run outside a session");

    let real = bench.root.path().join("it's a home").join("real bin").join("claude.cmd");
    std::fs::write(&real, "@exit /b -1073741819\r\n").unwrap();
    let crashed = command(&bench, "claude", &[]).envs(bench.session_env()).output().unwrap();
    assert_eq!(crashed.status.code(), Some(-1073741819), "{crashed:?}");
}
