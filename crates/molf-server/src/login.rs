//! The daemon's environment (D208): the login shell's, never that of whoever
//! started it. A daemon outlives the terminal it was started from, and every
//! session it ever starts would carry that terminal's leftovers — the
//! `VSCODE_IPC_HOOK_CLI` of a VS Code long closed, another emulator's
//! variables — while a list of what to clean out is never complete.
//!
//! So the daemon asks the person's shell, as Zed and VS Code do: `$SHELL -l
//! -i -c 'molf-server print-env FILE'`, from the environment `login(1)`
//! would start it in, the answer in a file of its own so that whatever the
//! profile prints is not in it. A file and not an inherited descriptor:
//! NixOS's interactive bash closes fd 3 before the command runs. Interactive first, since many people set
//! `PATH` in `.bashrc` or `.zshrc`; without `-i` when that fails; when
//! neither answers in time, the daemon keeps what it was given and says so.
//! Measured on the owner's zsh with home-manager: 139 ms, once per daemon.
//!
//! Windows has no login shell to ask: the environment a new logon would get
//! is in the registry, and the daemon takes that one (D266) — as each of its
//! sessions does again when it starts, so that what a person installs while
//! the daemon runs is found.

#[cfg(unix)]
use std::{
    io,
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    process::{Command, Stdio},
    time::Instant,
};
use std::{collections::BTreeMap, ffi::OsString, path::Path, time::Duration};

/// The person's environment as the registry has it now (D266).
#[cfg(windows)]
pub fn environment(_runtime: &Path, _wait: Duration) -> Option<BTreeMap<String, String>> {
    let env: BTreeMap<String, String> = molf_session::base_environment()
        .into_iter()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    env.keys().any(|name| name.eq_ignore_ascii_case("PATH")).then_some(env)
}

/// What `login(1)` starts a shell with, taken from this process: who the
/// person is, and the locale PAM gave the session (`pam_env` reads
/// `/etc/default/locale` on Debian; no profile sets it). Everything else is
/// the profile's to say. `PATH` is the system's default, which every
/// profile extends — `/etc/profile` on NixOS and `path_helper` on macOS set
/// the whole of it.
#[cfg(unix)]
const FROM_LOGIN: &[&str] = &["HOME", "USER", "LOGNAME", "SHELL", "LANG", "TZ", "TMPDIR"];
#[cfg(unix)]
const DEFAULT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// What belongs to one connection or one shell, not to a daemon that
/// outlives them: an ssh connection's addresses (its agent comes through the
/// proxy's link), the shell's depth and folder, a runtime directory another
/// login may see differently (D207), and what this lookup itself set.
#[cfg(unix)]
fn dropped(name: &str) -> bool {
    name.starts_with("SSH_")
        || matches!(name, "SHLVL" | "XDG_RUNTIME_DIR" | "PWD" | "OLDPWD" | "_" | "TERM" | "MOLF_RESOLVING_ENVIRONMENT")
}

/// The environment this daemon runs with and hands its sessions; `None`
/// when the shell gave none, and the daemon keeps its own.
/// `runtime` is where the answer is written: private to the user (D207).
/// `wait` is how long each try may take (`Timing::login_shell`).
#[cfg(unix)]
pub fn environment(runtime: &Path, wait: Duration) -> Option<BTreeMap<String, String>> {
    let shell = std::env::var("SHELL").ok().filter(|s| s.starts_with('/')).unwrap_or_else(|| "/bin/sh".into());
    let answer = runtime.join(format!("login-env.{}", std::process::id()));
    let found = ["-l -i", "-l"].iter().find_map(|flags| match ask_shell(&shell, flags, &answer, wait) {
        Ok(env) if env.contains_key("PATH") => Some(env),
        Ok(_) => {
            tracing::warn!("login: {shell} {flags} gave no PATH");
            None
        }
        Err(error) => {
            tracing::warn!("login: {shell} {flags} gave no environment: {error}");
            None
        }
    });
    let _ = std::fs::remove_file(&answer);
    let mut env = found?;
    env.retain(|name, _| !dropped(name));
    Some(env)
}

/// This process's environment replaced by `env`, before the daemon is: a
/// process alone with its main thread is the only one that may do it.
pub fn become_(env: BTreeMap<String, String>) {
    let old: Vec<OsString> = std::env::vars_os().map(|(name, _)| name).collect();
    // SAFETY: called from `main` before the daemon exists; no other thread
    // runs yet that could read the environment while it changes.
    unsafe {
        for name in old {
            std::env::remove_var(name);
        }
        for (name, value) in env {
            std::env::set_var(name, value);
        }
    }
}

#[cfg(unix)]
fn ask_shell(shell: &str, flags: &str, answer: &Path, wait: Duration) -> io::Result<BTreeMap<String, String>> {
    let _ = std::fs::remove_file(answer);
    let quote = |text: String| format!("'{}'", text.replace('\'', r"'\''"));
    let me = std::env::current_exe()?;
    let command = format!("exec {} print-env {}", quote(me.display().to_string()), quote(answer.display().to_string()));
    let mut child = Command::new(shell);
    child
        .args(flags.split(' '))
        .arg("-c")
        .arg(command)
        .env_clear()
        .envs(FROM_LOGIN.iter().filter_map(|name| Some((*name, std::env::var_os(name)?))))
        .envs(std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("LC_")))
        .env("PATH", DEFAULT_PATH)
        .env("TERM", "dumb")
        // A profile can skip what is slow or interactive when it sees this.
        .env("MOLF_RESOLVING_ENVIRONMENT", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: only async-signal-safe calls between fork and exec. A session
    // of its own, so an interactive shell does not try to take a terminal,
    // and so the whole group can be killed on a timeout.
    unsafe {
        child.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut process = child.spawn()?;
    let deadline = Instant::now() + wait;
    let finished = loop {
        match process.try_wait() {
            Ok(Some(_)) => break Ok(true),
            Ok(None) if Instant::now() > deadline => break Ok(false),
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            // Not returned at once: the group below must go either way.
            Err(error) => break Err(error),
        }
    };
    // Whatever the profile left running in the background goes with it.
    // SAFETY: a signal to the group the child leads.
    unsafe { libc::kill(-(process.id() as libc::pid_t), libc::SIGKILL) };
    let _ = process.wait();
    if !finished? {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in ten seconds"));
    }
    // A non-zero exit is borne when the list came through whole: some
    // profiles end with a failing command.
    let bytes = std::fs::read(answer)?;
    Ok(bytes
        .split(|b| *b == 0)
        .filter_map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            let (name, value) = entry.split_once('=')?;
            (!name.is_empty()).then(|| (name.to_string(), value.to_string()))
        })
        .collect())
}

/// `molf-server print-env FILE`: this process's environment, `NAME=value`
/// entries separated by NUL, into a new file only this user can read.
pub fn print_env(path: &str) -> i32 {
    use std::io::Write as _;
    let mut out = Vec::new();
    for (name, value) in std::env::vars_os() {
        out.extend(name.as_encoded_bytes());
        out.push(b'=');
        out.extend(value.as_encoded_bytes());
        out.push(0);
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(path);
    match file.and_then(|mut file| file.write_all(&out)) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}
