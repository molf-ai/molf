//! `molf-server proxy [--replace]`: what a window on another machine runs
//! through `ssh` (D201). It makes sure this machine's daemon runs — of this
//! build — and then joins its own standard streams to the daemon's socket.
//! The protocol is the window's and the daemon's; the proxy is a pipe and
//! reads none of it (D206).
//!
//! Before the pipe, one line, the only thing that must be read across
//! builds (D204), so it is simpler than the protocol and never changes:
//!
//! ```text
//! {"status":"ready"}
//! {"status":"build_mismatch","daemon":"a1b2c3d","proxy":"e4f5g6h"}
//! {"status":"failed"}
//! ```
//!
//! Codes, not sentences: the window words them from its own catalogue. On
//! `build_mismatch` the proxy leaves; `--replace` stops the daemon of the
//! other build first — every session on it stops with it — and starts this
//! one.
//!
//! The daemon it starts is detached like the window's (DM1, DM2), so a
//! dropped `ssh` or a closed window leaves it running; it goes by DM3. Its
//! environment is the login shell's, not that of `ssh host cmd`, which on
//! most systems has not read the person's profile (research/remote-ssh §2).

use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    os::unix::{net::UnixStream, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use molf_platform::Dirs;

/// How long a starting daemon may take to answer on its socket.
const START: Duration = Duration::from_secs(10);
/// How long a replaced daemon may take to let go of its lock.
const LEAVE: Duration = Duration::from_secs(10);
/// How long the login shell may take to print its environment; a profile
/// that waits for input (a conda prompt, a `read`) must not hang the window.
const LOGIN_SHELL: Duration = Duration::from_secs(10);

pub fn run(dirs: &Dirs, replace: bool, build: &str) -> i32 {
    match ready(dirs, replace, build) {
        Ok(Ready::Yes) => {}
        Ok(Ready::Mismatch(daemon)) => {
            say(&format!(r#"{{"status":"build_mismatch","daemon":{},"proxy":{}}}"#, json(&daemon), json(build)));
            return 0;
        }
        Err(error) => {
            tracing::error!("proxy: no daemon to join: {error}");
            say(r#"{"status":"failed"}"#);
            return 1;
        }
    }
    point_agent_link(dirs);
    let socket = match connect(dirs) {
        Ok(socket) => socket,
        Err(error) => {
            tracing::error!("proxy: the daemon's socket: {error}");
            say(r#"{"status":"failed"}"#);
            return 1;
        }
    };
    say(r#"{"status":"ready"}"#);
    pipe(socket);
    0
}

enum Ready {
    Yes,
    /// A daemon of another build answers; this is its build.
    Mismatch(String),
}

/// Whether a daemon runs is asked of its lock, not of its socket: a
/// connection opened only to look is a broken handshake in the daemon's log
/// every time a window connects.
fn ready(dirs: &Dirs, replace: bool, build: &str) -> io::Result<Ready> {
    dirs.ensure_runtime()?;
    if lock_held(dirs)? {
        let running = std::fs::read_to_string(dirs.build_file()).map(|s| s.trim().to_string()).unwrap_or_default();
        if running == build {
            return Ok(Ready::Yes);
        }
        if !replace {
            // A daemon from before builds were written down has none.
            return Ok(Ready::Mismatch(if running.is_empty() { "unknown".into() } else { running }));
        }
        stop_daemon(dirs)?;
    }
    start_daemon(dirs)?;
    Ok(Ready::Yes)
}

/// The daemon's socket, waiting for a daemon that is still starting: it
/// takes the lock, writes its build, then binds.
fn connect(dirs: &Dirs) -> io::Result<UnixStream> {
    let deadline = Instant::now() + START;
    loop {
        match UnixStream::connect(dirs.socket()) {
            Ok(socket) => return Ok(socket),
            Err(error) if Instant::now() > deadline => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// `SIGTERM` to the pid in the lock file, then a wait for the lock to come
/// free. Its sessions end as in a crash, and their records stay: the new
/// daemon brings them back as DM13 says, in their folders.
fn stop_daemon(dirs: &Dirs) -> io::Result<()> {
    let pid: libc::pid_t = std::fs::read_to_string(dirs.lock())?
        .trim()
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "no pid in the daemon's lock file"))?;
    // SAFETY: a plain syscall. The pid is read under the daemon's own lock,
    // which it holds for its whole life, so the number is its.
    if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let deadline = Instant::now() + LEAVE;
    while lock_held(dirs)? {
        if Instant::now() > deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the other daemon did not leave in time"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn lock_held(dirs: &Dirs) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let file = match std::fs::OpenOptions::new().read(true).open(dirs.lock()) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    // SAFETY: plain syscalls on a descriptor we own.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
        return Ok(false);
    }
    Ok(true)
}

/// This file with `daemon`, in the login shell's environment. It detaches
/// itself; the parent half exits at once and is waited for.
fn start_daemon(dirs: &Dirs) -> io::Result<()> {
    let env = login_environment();
    Command::new(std::env::current_exe()?)
        .arg("daemon")
        .args(dirs.as_args())
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(drop)
}

/// What `$SHELL -l -i` would have set, as Zed and VS Code take it: the
/// shell runs `molf-server print-env` and the list comes back on a pipe of
/// its own, so whatever the profile prints — banners, `fortune` — is not in
/// it. Interactive first, since many people set `PATH` in `.bashrc` or
/// `.zshrc`; without `-i` when that fails; this process's own environment
/// when neither answers in time.
fn login_environment() -> BTreeMap<String, String> {
    let shell = std::env::var("SHELL").ok().filter(|s| s.starts_with('/')).unwrap_or_else(|| "/bin/sh".into());
    let found = ["-l -i", "-l"].iter().find_map(|flags| match ask_shell(&shell, flags) {
        Ok(env) if env.contains_key("PATH") => Some(env),
        Ok(_) => None,
        Err(error) => {
            tracing::warn!("proxy: {shell} {flags} gave no environment: {error}");
            None
        }
    });
    let mut env = found.unwrap_or_else(|| std::env::vars().collect());
    // What belongs to one connection or one shell, not to a daemon that
    // outlives them: the ssh connection's addresses and agent (the agent
    // comes through `point_agent_link`), the shell's depth, and a runtime
    // directory another login may see differently (D207).
    env.retain(|name, _| {
        !(name.starts_with("SSH_")
            || matches!(
                name.as_str(),
                "SHLVL" | "XDG_RUNTIME_DIR" | "PWD" | "OLDPWD" | "_" | "TERM" | "MOLF_RESOLVING_ENVIRONMENT"
            ))
    });
    env
}

fn ask_shell(shell: &str, flags: &str) -> io::Result<BTreeMap<String, String>> {
    let mut fds = [0; 2];
    // SAFETY: a plain syscall into an array of ours.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let (read_end, write_end) = (fds[0], fds[1]);
    let me = std::env::current_exe()?;
    let command = format!("exec '{}' print-env 3", me.display().to_string().replace('\'', r"'\''"));
    let mut child = Command::new(shell);
    child
        .args(flags.split(' '))
        .arg("-c")
        .arg(command)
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
        child.pre_exec(move || {
            libc::setsid();
            if libc::dup2(write_end, 3) < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::close(read_end);
            Ok(())
        });
    }
    let spawned = child.spawn();
    // SAFETY: ours to close; the child holds its own copy as fd 3.
    unsafe { libc::close(write_end) };
    let mut process = match spawned {
        Ok(process) => process,
        Err(error) => {
            unsafe { libc::close(read_end) };
            return Err(error);
        }
    };
    // SAFETY: the read end is ours alone from here on.
    let mut reader = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(read_end) };
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = done.send(reader.read_to_end(&mut bytes).map(|_| bytes));
    });
    let read = finished.recv_timeout(LOGIN_SHELL);
    // Whatever the profile left running in the background goes with it.
    // SAFETY: a signal to the group the child leads.
    unsafe { libc::kill(-(process.id() as libc::pid_t), libc::SIGKILL) };
    let _ = process.wait();
    let bytes = match read {
        Ok(read) => read?,
        Err(_) => return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in ten seconds")),
    };
    // A non-zero exit is borne when the list came through whole: some
    // profiles end with a failing command.
    Ok(bytes
        .split(|b| *b == 0)
        .filter_map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            let (name, value) = entry.split_once('=')?;
            (!name.is_empty()).then(|| (name.to_string(), value.to_string()))
        })
        .collect())
}

/// `molf-server print-env FD`: this process's environment, `NAME=value`
/// entries separated by NUL, onto descriptor `FD`.
pub fn print_env(fd: &str) -> i32 {
    let Ok(fd) = fd.parse::<i32>() else { return 2 };
    let mut out = Vec::new();
    for (name, value) in std::env::vars_os() {
        out.extend(name.as_encoded_bytes());
        out.push(b'=');
        out.extend(value.as_encoded_bytes());
        out.push(0);
    }
    // SAFETY: the descriptor was handed to us for this.
    let mut file = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    if file.write_all(&out).is_ok() { 0 } else { 1 }
}

/// Sessions take `SSH_AUTH_SOCK` from a link that follows the newest
/// connection, so `git push` in a session works while somebody is connected
/// with a forwarded agent, rather than with the agent of whoever started the
/// daemon days ago — gone with their connection (tmux's
/// `update-environment`).
fn point_agent_link(dirs: &Dirs) {
    let Some(agent) = std::env::var_os("SSH_AUTH_SOCK").filter(|a| Path::new(a).is_absolute()) else { return };
    let link = dirs.ssh_agent_link();
    let fresh = dirs.runtime.join(format!("ssh-agent.sock.{}", std::process::id()));
    let _ = std::fs::remove_file(&fresh);
    if let Err(error) = std::os::unix::fs::symlink(&agent, &fresh).and_then(|()| std::fs::rename(&fresh, &link)) {
        tracing::warn!("proxy: the ssh agent link not moved: {error}");
        let _ = std::fs::remove_file(&fresh);
    }
}

/// The status line, flushed before a byte of the protocol.
fn say(line: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

fn json(text: &str) -> String {
    let escaped: String = text.chars().filter(|c| !c.is_control()).collect::<String>().replace('\\', r"\\");
    format!("\"{}\"", escaped.replace('"', "\\\""))
}

/// Standard input into the socket, the socket into standard output, until
/// either side is done. The window's end closing is the end: the daemon
/// sees the connection go, as it would a window's.
fn pipe(socket: UnixStream) {
    let mut to_daemon = match socket.try_clone() {
        Ok(socket) => socket,
        Err(error) => return tracing::error!("proxy: {error}"),
    };
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut to_daemon);
        let _ = to_daemon.shutdown(std::net::Shutdown::Write);
    });
    let mut from_daemon = socket;
    let mut out = io::stdout().lock();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match from_daemon.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            // Flushed per read: a frame held back waits for the next one.
            Ok(n) => {
                if out.write_all(&buffer[..n]).and_then(|()| out.flush()).is_err() {
                    break;
                }
            }
        }
    }
}
