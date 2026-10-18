//! Running one program for the Changes panel: in a folder, with an
//! environment, a time limit and a cap on what it prints (D301).
//!
//! The program leads a session of its own: no controlling terminal, so an
//! `ssh` under `git push` that wants a passphrase fails instead of waiting
//! for a keyboard nobody has; and one group, so a timeout stops `git` with
//! the `ssh`, the hooks and the `gh` it started.

use std::{
    ffi::{OsStr, OsString},
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

use molf_platform::process::{Group, wait_without_reaping};

/// The environment a program runs in, whole: nothing of the daemon's own
/// leaks in beside it.
pub type Env = Vec<(OsString, OsString)>;

/// What a finished program left.
#[derive(Debug)]
pub struct Ran {
    /// `None` when a signal ended it.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
    /// More was printed on stdout than `Job::cap`.
    pub cut: bool,
}

impl Ran {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

#[derive(Debug)]
pub enum RunError {
    /// No such program on the environment's `PATH`.
    Missing,
    TimedOut,
    /// The folder is gone, or the system would not start it.
    Io(std::io::Error),
}

/// One run: what, where, with what, for how long, and how much of its
/// output is kept.
pub struct Job<'a> {
    pub program: &'a str,
    pub args: Vec<OsString>,
    pub cwd: &'a Path,
    pub env: &'a Env,
    pub input: Option<&'a [u8]>,
    pub timeout: Duration,
    pub cap: usize,
}

/// What stderr keeps: the end of a hook's chatter is where it says why.
const STDERR_CAP: usize = 64 * 1024;

impl<'a> Job<'a> {
    pub fn new(program: &'a str, cwd: &'a Path, env: &'a Env) -> Self {
        Self {
            program,
            args: Vec::new(),
            cwd,
            env,
            input: None,
            timeout: Duration::from_secs(10),
            cap: 4 * 1024 * 1024,
        }
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args.extend(args.into_iter().map(|arg| arg.as_ref().to_os_string()));
        self
    }

    pub fn input(mut self, input: &'a [u8]) -> Self {
        self.input = Some(input);
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn cap(mut self, cap: usize) -> Self {
        self.cap = cap;
        self
    }

    pub fn run(self) -> Result<Ran, RunError> {
        let mut command = Command::new(self.program);
        command
            .args(&self.args)
            .current_dir(self.cwd)
            .env_clear()
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .stdin(if self.input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        Group::prepare_session(&mut command);
        #[cfg(not(unix))]
        Group::prepare(&mut command);
        molf_platform::process::no_console(&mut command);
        // A folder that is gone reads as a missing program to `spawn`: told
        // apart first, it is the folder's fault.
        if !self.cwd.is_dir() {
            return Err(RunError::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "no such folder")));
        }
        let mut child = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => RunError::Missing,
            _ => RunError::Io(error),
        })?;
        let group = Group::of(&child);
        let (mut stdout, mut stderr) = (child.stdout.take(), child.stderr.take());
        let stdin = child.stdin.take();
        let cap = self.cap;
        let (exited, waited) = mpsc::channel::<()>();
        let (timed_out, out, err) = std::thread::scope(|scope| {
            if let (Some(mut stdin), Some(input)) = (stdin, self.input) {
                // A program that reads none of it closes the pipe: that is
                // its business, not an error here.
                scope.spawn(move || drop(stdin.write_all(input)));
            }
            let out = scope.spawn(move || read_capped(stdout.as_mut(), cap));
            let err = scope.spawn(move || read_capped(stderr.as_mut(), STDERR_CAP));
            // The pid stays the group's name until it is reaped, which only
            // this thread does, after the waiter: a kill on timeout cannot
            // reach a stranger that took the number.
            let waiter = &child;
            scope.spawn(move || {
                wait_without_reaping(waiter);
                let _ = exited.send(());
            });
            let timed_out = waited.recv_timeout(self.timeout).is_err();
            if timed_out {
                group.kill();
                let _ = waited.recv();
            }
            (timed_out, out.join().unwrap_or_default(), err.join().unwrap_or_default())
        });
        let status = child.wait().map_err(RunError::Io)?;
        if timed_out {
            return Err(RunError::TimedOut);
        }
        Ok(Ran { code: status.code(), stdout: out.0, cut: out.1, stderr: String::from_utf8_lossy(&err.0).into_owned() })
    }
}

/// Everything the pipe gives, the first `cap` bytes of it kept: a writer
/// left blocked on a full pipe would never exit.
fn read_capped(pipe: Option<&mut impl Read>, cap: usize) -> (Vec<u8>, bool) {
    let Some(pipe) = pipe else { return (Vec::new(), false) };
    let (mut kept, mut cut, mut buffer) = (Vec::new(), false, [0u8; 16 * 1024]);
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = cap.saturating_sub(kept.len());
                kept.extend_from_slice(&buffer[..n.min(room)]);
                cut |= n > room;
            }
        }
    }
    (kept, cut)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn env() -> Env {
        std::env::vars_os().collect()
    }

    #[test]
    fn output_is_kept_up_to_the_cap_and_the_rest_drained() {
        let env = env();
        let ran = Job::new("sh", Path::new("/"), &env)
            .args(["-c", "head -c 200000 /dev/zero; echo done >&2"])
            .cap(1000)
            .run()
            .unwrap();
        assert!(ran.ok());
        assert_eq!(ran.stdout.len(), 1000);
        assert!(ran.cut);
        assert_eq!(ran.stderr, "done\n");
    }

    #[test]
    fn a_slow_program_is_stopped_with_what_it_started() {
        let env = env();
        let started = std::time::Instant::now();
        let result = Job::new("sh", Path::new("/"), &env)
            .args(["-c", "sleep 30 & sleep 30"])
            .timeout(Duration::from_millis(200))
            .run();
        assert!(matches!(result, Err(RunError::TimedOut)), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_missing_program_and_a_missing_folder_are_told_apart() {
        let env = env();
        let missing = Job::new("no-such-program-anywhere", Path::new("/"), &env).run();
        assert!(matches!(missing, Err(RunError::Missing)), "{missing:?}");
        let gone = Job::new("sh", Path::new("/no/such/folder"), &env).run();
        assert!(matches!(gone, Err(RunError::Io(_))), "{gone:?}");
    }

    #[test]
    fn input_goes_to_stdin_and_nothing_inherits_a_terminal() {
        let env = env();
        let ran =
            Job::new("sh", Path::new("/"), &env).args(["-c", "cat; tty || true"]).input(b"hello\n").run().unwrap();
        assert!(ran.text().starts_with("hello\nnot a tty"), "{:?}", ran.text());
    }
}
